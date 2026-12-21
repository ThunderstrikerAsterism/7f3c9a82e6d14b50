//! Shared UI layout allocations, reserved geometry and dock rendering.
//! Business state and persisted window/split sizes remain in layout.rs.
use eframe::egui::{self,Align,Color32,Layout,Rect,Sense,Ui,UiBuilder,Vec2};
use crate::{theme,typography};
use crate::ui_primitives::{text_exceeds_rect,truncated_label_for_explicit_tooltip,truncated_label,overflow_tooltip};
use crate::scrollbar::{scroll_area,ScrollAxes};
use crate::card::docked_section_body_height;
use crate::table::management_table_data_width;

pub(crate) mod geometry;
pub(crate) mod pixel_paint;
use geometry::{aligned_rect,AlignedUiBuilderExt,SharedAllocationExt,SharedUiClipExt,SharedPainterClipExt,
    set_fixed_height,CardWidthPolicy,UiWidthPolicyExt};

#[cfg(test)]
mod logical_alignment_tests{
    use super::*;
    use egui::emath::GuiRounding as _;
    use super::geometry::{SharedPainterClipExt,reserve_min_size,reserve_min_height};

    #[test]
    fn wrapped_actions_keep_both_gaps_independent_of_parent(){
        let ctx=crate::ui_test_support::test_context();
        let screen=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(640.0,600.0));
        let _=ctx.run(egui::RawInput{screen_rect:Some(screen),..Default::default()},|ctx|{
            egui::CentralPanel::default().show(ctx,|root|{
                for (index,(width,count,parent)) in [
                    (180.0,1,0.0),(180.0,3,0.0),(180.0,4,13.0),(540.0,4,0.0)
                ].into_iter().enumerate(){
                    let bounds=Rect::from_min_size(egui::pos2(20.0,20.0+index as f32*130.0),
                        Vec2::new(width,120.0));
                    let mut group=root.new_child(UiBuilder::new().id_salt(index)
                        .aligned_max_rect(bounds).layout(Layout::top_down(Align::Min)));
                    group.spacing_mut().item_spacing=Vec2::splat(parent);
                    let rects=wrapped_actions(&mut group,|row|{
                        (0..count).map(|i|crate::button::action_with_min_width(
                            row,["A","B","C","D"][i],theme::ButtonRole::Emphasized,i!=1,80.0
                        ).rect).collect::<Vec<_>>()
                    });
                    assert_eq!(group.spacing().item_spacing,Vec2::splat(parent));
                    for rect in &rects{
                        assert!(rect.right()<=bounds.right()+0.5);
                        assert_eq!(rect.height(),rects[0].height());
                    }
                    for (i,pair) in rects.windows(2).enumerate(){
                        if width<200.0 && i==1{
                            assert_eq!(pair[1].top()-pair[0].bottom(),8.0);
                            assert_eq!(pair[1].left(),rects[0].left());
                        }else{
                            assert_eq!(pair[1].left()-pair[0].right(),8.0);
                            assert_eq!(pair[1].top(),pair[0].top());
                        }
                    }
                }
            });
        });
    }

    #[test]
    fn shared_size_constraints_preserve_native_layout_semantics(){
        let ctx=crate::ui_test_support::test_context();
        let screen=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(600.0,500.0));
        let _=ctx.run(egui::RawInput{screen_rect:Some(screen),..Default::default()},|ctx|{
            egui::CentralPanel::default().show(ctx,|root|{
                let bounds=Rect::from_min_size(egui::pos2(20.0,20.0),Vec2::new(300.0,200.0));
                for (index,target) in [43.01_f32,81.19,123.0].into_iter().enumerate(){
                    let child=|root:&mut Ui,key|root.new_child(UiBuilder::new()
                        .id_salt((index,key)).aligned_max_rect(bounds).layout(Layout::top_down(Align::Min)));
                    let mut fixed=child(root,"fixed");
                    let mut reference=child(root,"native fixed");
                    set_fixed_height(&mut fixed,target);
                    reference.set_height(target.round_ui());
                    assert_eq!(fixed.min_rect(),reference.min_rect());
                    assert_eq!(fixed.max_rect(),reference.max_rect());
                    assert_eq!(fixed.min_rect().height(),target.round_ui());
                    let mut minimum=child(root,"minimum");
                    let mut reference=child(root,"native minimum");
                    reserve_min_height(&mut minimum,target);
                    reference.set_min_height(target.round_ui());
                    assert_eq!(minimum.min_rect(),reference.min_rect());
                    assert_eq!(minimum.max_rect(),reference.max_rect());
                    let mut sized=child(root,"min size");
                    let mut reference=child(root,"native min size");
                    reserve_min_size(&mut sized,Vec2::new(target+10.0,target));
                    reference.set_min_size(Vec2::new((target+10.0).round_ui(),target.round_ui()));
                    assert_eq!(sized.min_rect(),reference.min_rect());
                    assert_eq!(sized.max_rect(),reference.max_rect());
                    let mut width=child(root,"width");
                    let mut reference=child(root,"native width");
                    width.apply_shared_width(CardWidthPolicy::Fixed,target);
                    reference.set_width(target.round_ui());
                    assert_eq!(width.min_rect(),reference.min_rect());
                    assert_eq!(width.max_rect(),reference.max_rect());
                    let mut bounded=child(root,"bounded width");
                    let mut old_bounded=child(root,"previous bounded width");
                    bounded.apply_shared_width(CardWidthPolicy::Bounded,target);
                    old_bounded.set_width(target.round_ui());
                    old_bounded.set_max_width(target.round_ui());
                    assert_eq!(bounded.min_rect(),old_bounded.min_rect());
                    assert_eq!(bounded.max_rect(),old_bounded.max_rect());
                    assert_eq!(bounded.cursor(),old_bounded.cursor());
                }
            });
        });
    }

    #[test]
    fn shared_allocation_preserves_native_rects_responses_and_cursor(){
        let ctx=crate::ui_test_support::test_context();
        let screen=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(640.0,480.0));
        let _=ctx.run(egui::RawInput{screen_rect:Some(screen),..Default::default()},|ctx|{
            egui::CentralPanel::default().show(ctx,|root|{
                let bounds=Rect::from_min_size(egui::pos2(32.0,32.0),Vec2::new(540.0,380.0));
                let size=Vec2::new(83.019,24.113);
                let expected=size.round_ui();
                for (index,layout) in [
                    Layout::top_down(Align::Min),
                    Layout::left_to_right(Align::Center),
                    Layout::right_to_left(Align::Center),
                    Layout::top_down(Align::Center).with_cross_justify(true),
                ].into_iter().enumerate(){
                    let mut actual=root.new_child(UiBuilder::new().id_salt((index,"allocation actual"))
                        .aligned_max_rect(bounds).layout(layout));
                    let mut native=root.new_child(UiBuilder::new().id_salt((index,"allocation native"))
                        .aligned_max_rect(bounds).layout(layout));
                    let (a,ar)=actual.shared_allocate_exact_size(size,Sense::click());
                    let (b,br)=native.allocate_exact_size(expected,Sense::click());
                    assert_eq!(a,b);
                    assert_eq!(ar.rect,br.rect);
                    assert_eq!(actual.cursor(),native.cursor());
                    let (_,a)=actual.shared_allocate_space(size);
                    let (_,b)=native.allocate_space(expected);
                    assert_eq!(a,b);
                    assert_eq!(actual.cursor(),native.cursor());
                    let a=actual.shared_allocate_response(size,Sense::hover());
                    let b=native.allocate_response(expected,Sense::hover());
                    assert_eq!(a.rect,b.rect);
                    assert_eq!(actual.cursor(),native.cursor());
                    let draw=|ui:&mut Ui|ui.label("allocation").rect;
                    let a=actual.shared_allocate_ui_with_layout(size,Layout::top_down(Align::Min),draw);
                    let b=native.allocate_ui_with_layout(expected,Layout::top_down(Align::Min),draw);
                    assert_eq!(a.inner,b.inner);
                    assert_eq!(a.response.rect,b.response.rect);
                    let a=actual.shared_add_sized(size,egui::Button::new("button"));
                    let b=native.add_sized(expected,egui::Button::new("button"));
                    assert_eq!(a.rect,b.rect);
                    assert_eq!(actual.cursor(),native.cursor());
                    assert_eq!(actual.min_rect(),native.min_rect());
                }
            });
        });
    }

    #[test]
    fn shared_clip_preserves_parent_bounds_and_layout(){
        let ctx=crate::ui_test_support::test_context();
        let screen=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(640.0,480.0));
        let _=ctx.run(egui::RawInput{screen_rect:Some(screen),..Default::default()},|ctx|{
            egui::CentralPanel::default().show(ctx,|root|{
                let parent=Rect::from_min_max(egui::pos2(40.013,50.019),egui::pos2(230.17,210.23));
                let requested=Rect::from_min_max(egui::pos2(10.01,80.03),egui::pos2(180.19,270.04));
                let bounds=Rect::from_min_max(egui::pos2(20.0,20.0),egui::pos2(300.0,300.0));
                let mut child=root.new_child(UiBuilder::new().id_salt("shared clip test")
                    .aligned_max_rect(bounds).layout(Layout::top_down(Align::Min)));
                child.use_owner_pane_clip(parent);
                let cursor=child.cursor();
                let min=child.min_rect();
                let max=child.max_rect();
                let expected=parent.intersect(requested);
                let painter=child.painter().with_shared_clip(requested);
                assert_eq!(painter.clip_rect(),expected);
                assert_eq!(child.clip_rect(),parent);
                child.restrict_shared_clip(requested);
                assert_eq!(child.clip_rect(),expected);
                child.restrict_shared_clip(bounds);
                assert_eq!(child.clip_rect(),expected,"child cannot widen inherited clip");
                let outside=Rect::from_min_max(egui::pos2(310.0,310.0),egui::pos2(340.0,340.0));
                child.restrict_shared_clip(outside);
                assert!(!child.clip_rect().is_positive(),"disjoint clipping must not expose any content");
                assert_eq!(child.cursor(),cursor);
                assert_eq!(child.min_rect(),min);
                assert_eq!(child.max_rect(),max);
            });
        });
    }

    #[test]
    fn adjacent_fractional_rects_share_rounded_edges_without_drift(){
        for scale in [1.0_f32,1.25,1.5,1.75,2.0]{
            let origin=egui::pos2(7.13/scale,11.17/scale);
            let outer=Rect::from_min_size(origin,Vec2::new(615.23/scale,801.19/scale));
            let edge=outer.top()+outer.height()*0.425;
            let top=aligned_rect(Rect::from_min_max(outer.min,egui::pos2(outer.right(),edge)));
            let bottom=aligned_rect(Rect::from_min_max(egui::pos2(outer.left(),edge),outer.max));
            assert_eq!(top.bottom(),bottom.top());
            assert_eq!(top.union(bottom),aligned_rect(outer));
            for rect in [top,bottom]{
                assert_eq!(rect,rect.round_ui());
                assert_eq!(rect,aligned_rect(rect));
            }
        }
    }
}

/// Semantic layout profiles. Screen modules choose a content role, never
/// a numeric spacing override. Preserve the reviewed spacing for each role.
#[derive(Clone,Copy)]
pub(crate) enum SpacingRole{
    Toolbar,ToolbarInput,CompactActions,WrappedActions,SummaryStrip,FormColumns,
    AccountFields,ReportMetrics,ReportMetricPair,SplitWorkspace,
    ExplicitVertical,ExplicitHorizontal,DocumentBody,WorkflowDetail,TagChips,KakaoIconMode,
}
// horizontal_wrapped bounds its child to a single interaction row. After
// end_row, a scoped button beyond that bound can start halfway across the
// gap. Let the cursor grow downwards, retaining the parent's clip and width.
// scope_builder advances the parent by the rows actually used.
pub(crate) fn wrapped_actions<R>(ui:&mut Ui,draw:impl FnOnce(&mut Ui)->R)->R{
    let mut bounds=ui.available_rect_before_wrap();
    bounds.max.y=f32::INFINITY;
    let layout=Layout::left_to_right(Align::Min).with_main_wrap(true);
    ui.scope_builder(UiBuilder::new().aligned_max_rect(bounds).layout(layout),|row|{
        apply_spacing_role(row,SpacingRole::WrappedActions);
        row.set_row_height(theme::ACTION_STANDARD_HEIGHT);
        draw(row)
    }).inner
}

/// Keep paired reception actions at their content widths. Available pane
/// space stays empty rather than stretching two buttons to the pane edges.
/// The row wraps only if Korean labels cannot fit without clipping.
pub(crate) fn paired_actions(
    ui: &mut Ui,
    left: (&str, theme::ButtonRole, bool),
    right: (&str, theme::ButtonRole, bool),
) -> (egui::Response, egui::Response) {
    wrapped_actions(ui,|ui| {
        (
            crate::button::action(ui, left.0, left.1, left.2),
            crate::button::action(ui, right.0, right.1, right.2),
        )
    })
}

pub(crate) fn apply_spacing_role(ui:&mut Ui,role:SpacingRole){
    if matches!(role,SpacingRole::ExplicitVertical|SpacingRole::DocumentBody){
        crate::ui_primitives::apply_explicit_vertical_spacing(ui);
        return;
    }
    let spacing=ui.spacing_mut();
    match role{
        SpacingRole::Toolbar=>spacing.item_spacing.x=theme::SPACE_8,
        SpacingRole::ToolbarInput=>{
            spacing.item_spacing.x=theme::SPACE_8;
            spacing.interact_size.y=theme::INPUT_HEIGHT;
        }
        SpacingRole::CompactActions=>spacing.item_spacing.x=theme::SPACE_4,
        SpacingRole::WrappedActions|SpacingRole::SummaryStrip|SpacingRole::TagChips=>spacing.item_spacing=Vec2::splat(theme::SPACE_8),
        SpacingRole::FormColumns|SpacingRole::SplitWorkspace=>spacing.item_spacing.x=theme::SPACE_12,
        SpacingRole::AccountFields=>spacing.item_spacing.x=theme::SPACE_8,
        SpacingRole::ReportMetrics=>spacing.item_spacing=Vec2::new(theme::SPACE_12,theme::SPACE_8),
        SpacingRole::ReportMetricPair=>spacing.item_spacing.x=theme::SPACE_4,
        SpacingRole::ExplicitVertical|SpacingRole::DocumentBody=>unreachable!(),
        SpacingRole::ExplicitHorizontal=>spacing.item_spacing.x=0.0,
        SpacingRole::KakaoIconMode=>spacing.item_spacing.x=theme::KAKAO_ICON_MODE_GAP,
        SpacingRole::WorkflowDetail=>spacing.item_spacing.y=theme::SPACING,
    }
}

/// A direct-entry worksheet has no left document column; retain the
/// approved manual split gap only when both columns are visible.
pub(crate) fn apply_manual_workspace_spacing(ui:&mut Ui,direct_input:bool){
    ui.spacing_mut().item_spacing.x=if direct_input{0.0}else{theme::MANUAL_COLUMN_GAP};
}

/// Fixed row delegates the immutable parent allocation to geometry.
pub(crate) fn fixed_row<R>(ui:&mut Ui,size:Vec2,layout:Layout,add_contents:impl FnOnce(&mut Ui)->R)->(Rect,R){
    #[cfg(test)]
    let trace=(crate::ui_test_support::form_trace_start(),ui.clip_rect());
    let result=geometry::fixed_detached_row(ui,size,layout,add_contents);
    #[cfg(test)]
    crate::ui_test_support::record_fixed_layout_row(trace.0,result.0,trace.1);
    result
}

pub(crate) fn interview_multiselect_footer(ui:&mut Ui,id:&str,complete:&mut bool,ready:bool){
    let opacity=crate::ui_effects::interview_action_opacity(ui,id,ready&&!*complete);
    if !ready&&!*complete{return;}
    let size=egui::vec2(ui.available_width(),theme::ACTION_STANDARD_HEIGHT);
    fixed_row(ui,size,Layout::right_to_left(Align::Center),|ui|{
        if *complete{ui.label(crate::typography::caption("선택을 완료했습니다."));}
        else if ready&&crate::ui_effects::reveal_paint(ui,|ui|(crate::button::action(ui,"선택 완료",theme::ButtonRole::Standard,true).clicked(),opacity)){*complete=true;}
    });
}
/// Fixed result viewport uses the shared scrollbar owner.
pub(crate) fn fixed_result_viewport<R>(
    ui:&mut Ui,id:&str,height:f32,render:impl FnOnce(&mut Ui)->R
)->(Rect,R){
    crate::scrollbar::fixed_result_viewport(ui,id,height,render)
}

/// Keep a trailing result in the original row, but draw it after the
/// following interactive controls have updated the same state.
pub(crate) fn fixed_row_with_deferred_trailing<S>(
    ui:&mut Ui,id:&str,state:&mut S,
    leading:impl FnOnce(&mut Ui,&mut S),
    following:impl FnOnce(&mut Ui,&mut S),
    trailing:impl FnOnce(&mut Ui,&S),
){
    let width=ui.available_width();
    let (_,mut result)=fixed_row(ui,Vec2::new(width,theme::INPUT_HEIGHT),
        Layout::left_to_right(Align::Center),|toolbar|{
            leading(toolbar,state);
            let rect=aligned_rect(toolbar.available_rect_before_wrap());
            let mut result=toolbar.new_child(UiBuilder::new().id_salt(id)
                .aligned_max_rect(rect).layout(Layout::right_to_left(Align::Center)));
            result.restrict_shared_clip(rect.intersect(toolbar.clip_rect()));
            result.spacing_mut().item_spacing.x=theme::SPACE_4;
            result
        });
    following(ui,state);
    trailing(&mut result,state);
}


const SEARCH_ACTION_WIDTH:f32=96.0;

// The two search toolbars share one measured caption budget per render.
fn search_action_width(ctx:&egui::Context,style:&egui::Style)->f32{
    ["검색","다시 검색"].into_iter()
        .map(|text|crate::button::registry_action_width_at(ctx,style,text,theme::ButtonRole::Standard,SEARCH_ACTION_WIDTH))
        .fold(0.0,f32::max)
}

fn search_action_stacked(width:f32,button_width:f32)->bool{
    width<button_width+theme::SPACE_8+120.0
}

fn search_action_height(height:f32,stacked:bool)->f32{
    height+if stacked{theme::SPACE_8+theme::ACTION_STANDARD_HEIGHT}else{0.0}
}

/// Fixed search body owns the toolbar gaps, button budget and result height.
pub(crate) fn search_body<R>(ui:&mut Ui,height:f32,contents:impl FnOnce(&mut Ui,f32,f32)->R)->R{
    let button_width=search_action_width(ui.ctx(),ui.style());
    let stacked=search_action_stacked(ui.available_width(),button_width);
    let list_height=(height-search_action_height(theme::INPUT_HEIGHT,stacked)
        -theme::ACTION_STANDARD_HEIGHT-2.0*theme::SPACE_8).max(1.0);
    fixed_row(ui,Vec2::new(ui.available_width(),height),Layout::top_down(Align::Min),|body|
        contents(body,list_height,button_width)).1
}

/// Preserve native button caption space; stack the action below the leading
/// content if both controls cannot share a usable row.
fn search_action_row<R>(ui:&mut Ui,height:f32,button_width:f32,draw:impl FnOnce(&mut Ui,f32,f32)->R)->R{
    let width=ui.available_width().max(1.0);
    let stacked=search_action_stacked(width,button_width);
    let action_width=button_width.min(width);
    let leading_width=if stacked{width}else{(width-action_width-theme::SPACE_8).max(1.0)};
    let layout=if stacked{Layout::top_down(Align::Min)}else{Layout::left_to_right(Align::Center)};
    let result=fixed_row(ui,Vec2::new(width,search_action_height(height,stacked)),layout,|row|{
        row.spacing_mut().item_spacing.x=0.0;
        draw(row,leading_width,action_width)
    }).1;
    ui.add_space(theme::SPACE_8);
    result
}

/// Render the native query field before business invalidation, then evaluate
/// the search action against the updated state. Callers cannot render widgets
/// or override the field width, hint, and action caption through this role.
pub(crate) fn search_input_row<S>(ui:&mut Ui,state:&mut S,button_width:f32,
    editor_id:egui::Id,editable:bool,ime_guard:bool,focus:bool,
    query:fn(&mut S)->&mut String,after_edit:impl FnOnce(&mut S,bool),
    enabled:impl FnOnce(&S)->bool)->bool{
    search_action_row(ui,theme::INPUT_HEIGHT,button_width,|row,leading,width|{
        fixed_row(row,Vec2::new(leading,theme::INPUT_HEIGHT),Layout::left_to_right(Align::Center),|slot|{
            let response=slot.add_enabled_ui(editable,|slot|
                crate::input::suggestion_text_field_with_hint(slot,query(state),leading,editor_id,ime_guard,
                    "도로명, 지번, 건물명, 우편번호 검색",false)).inner;
            if focus{response.request_focus();}
            after_edit(state,response.changed());
        });
        row.add_space(theme::SPACE_8);
        crate::button::action_with_min_width(row,"검색",theme::ButtonRole::Standard,enabled(state),width).clicked()
    })
}

/// Search status stays above the scroll viewport, without a continuation button.
pub(crate) fn search_status_row(ui:&mut Ui,status:&str,has_error:bool){
    let ink=if has_error{theme::message_ink(theme::MessageInkRole::Danger)}
        else{theme::text_ink(theme::TextRole::Metadata,theme::TextState::Normal)};
    fixed_status_slot(ui,ui.available_width(),theme::ACTION_STANDARD_HEIGHT,Some(status),Some(status),ink);
    ui.add_space(theme::SPACE_8);
}

/// Selected-address header separates postal metadata from transient status.
fn search_detail_header(ui:&mut Ui,postcode:&str,checking:bool,error:Option<&str>,enabled:bool,button_width:f32)->bool{
    search_action_row(ui,theme::ACTION_STANDARD_HEIGHT,button_width,|row,leading,width|{
        fixed_row(row,Vec2::new(leading,theme::ACTION_STANDARD_HEIGHT),Layout::left_to_right(Align::Center),|slot|{
            slot.add(truncated_label(typography::address_detail_metadata(postcode)));
            let status=if checking{Some("선택 주소 확인 중…")}else{error};
            fixed_status_slot(slot,slot.available_width(),theme::ACTION_STANDARD_HEIGHT,status,status,
                if error.is_some(){theme::message_ink(theme::MessageInkRole::Danger)}else{theme::text_ink(theme::TextRole::Metadata,theme::TextState::Normal)});
        });
        row.add_space(theme::SPACE_8);
        crate::button::action_with_min_width(row,"다시 검색",theme::ButtonRole::Standard,enabled,width).clicked()
    })
}

/// A selected address is one block. Editing always starts below that block.
fn search_detail_field(ui:&mut Ui,base:&str,building:&str,required:bool,
    input:impl FnOnce(&mut Ui,f32)->egui::Response)->egui::Response{
    let width=ui.available_width().max(1.0);
    let ink=theme::text_ink(theme::TextRole::Value,theme::TextState::Normal);
    let base_galley=typography::address_detail_primary_galley(ui,base,width);
    let (rect,_)=ui.shared_allocate_exact_size(Vec2::new(width,base_galley.size().y),Sense::hover());
    ui.painter().galley(rect.min,base_galley,ink);
    if !building.is_empty(){
        ui.add_space(theme::SPACE_4);
        ui.add(egui::Label::new(typography::address_detail_metadata(building)).wrap());
    }
    ui.add_space(theme::SPACE_8);
    let label=if required{"상세주소 (필수)"}else{"상세주소"};
    ui.add(egui::Label::new(typography::address_detail_metadata(label)).wrap());
    ui.add_space(theme::SPACE_4);
    input(ui,width)
}

/// The confirmation role owns native input, semantic text and space budget.
/// Callers provide data, focus identity, interaction state and measured action budget.
pub(crate) fn search_detail_form(ui:&mut Ui,postcode:&str,base:&str,building:&str,error:Option<&str>,
    detail:&mut String,detail_id:egui::Id,editable:bool,ime_guard:bool,required:bool,
    button_width:f32)->(bool,egui::Response){
    ui.scope(|form|{
        form.spacing_mut().item_spacing.y=0.0;
        let back=search_detail_header(form,postcode,!editable,error,editable&&!ime_guard,button_width);
        let missing=required&&detail.trim().is_empty();
        let response=search_detail_field(form,base,building,required,|row,width|{
            row.add_enabled_ui(editable,|row|
                crate::input::suggestion_text_field_with_hint(row,detail,width,detail_id,ime_guard,
                    "상세주소를 입력하세요.",missing)).inner
        });
        (back,response)
    }).inner
}

/// Reserve extra wrapped address lines on narrow forms, a building line and a label,
/// not the currently selected string length. The flow master owns two insets;
/// the fixed form owner reserves the native rail and clearance.
pub(crate) fn search_detail_geometry(ctx:&egui::Context,modal_width:f32)->(f32,f32){
    let button_width=search_action_width(ctx,&ctx.style());
    let content_width=crate::scrollbar::fixed_form_content_width(
        (modal_width-2.0*theme::MODAL_MASTER_CONTENT_INSET).max(1.0));
    let stacked=search_action_stacked(content_width,button_width);
    let (primary_line,secondary_line)=typography::address_detail_line_heights();
    let lines=if content_width<240.0 {4.0} else if content_width<400.0 {3.0} else {2.0};
    let height=search_action_height(theme::ACTION_STANDARD_HEIGHT,stacked)+theme::SPACE_8
        +lines*primary_line+theme::SPACE_8+theme::INPUT_HEIGHT+2.0*theme::SPACE_4+2.0*secondary_line;
    (height,button_width)
}

/// Keep bounded results scrollable without creating widgets for offscreen rows.
pub(crate) fn search_result_viewport(ui:&mut Ui,height:f32,
    rows:impl Iterator<Item=(usize,bool,bool)>,mut render:impl FnMut(&mut Ui,usize)){
    fixed_result_viewport(ui,"address-results",height,|list|{
        list.spacing_mut().item_spacing.y=0.0;
        let mut skipped=0.0;
        for (index,(count,similar,force)) in rows.enumerate(){
            let row_height=search_result_height(count,similar);
            let top=list.cursor().top()+skipped;
            if !force&&(top+row_height<list.clip_rect().top()||top>list.clip_rect().bottom()){
                skipped+=row_height;continue;
            }
            if skipped>0.0{list.shared_allocate_space(Vec2::new(0.0,skipped));skipped=0.0;}
            render(list,index);
        }
        if skipped>0.0{list.shared_allocate_space(Vec2::new(0.0,skipped));}
    });
}

/// A search hit occupies one grouped row. Only alternate official address
/// forms get separate hit targets; postal and building columns span all forms.
const ADDRESS_RESULT_LINE:f32=25.0;
fn search_result_height(form_count:usize,similar:bool)->f32{
    2.0*theme::SPACE_8 + form_count.max(2) as f32*ADDRESS_RESULT_LINE
        + if similar{ADDRESS_RESULT_LINE}else{0.0}
}

pub(crate) struct SearchResultLine<'a>{
    pub(crate) id:egui::Id,
    pub(crate) caption:&'a str,
    pub(crate) address:&'a str,
    pub(crate) selected:bool,
    pub(crate) primary:bool,
}

fn paint_search_result_text(ui:&Ui,rect:Rect,text:&str,font:egui::FontId,ink:Color32,
    max_rows:usize,centered:bool)->bool{
    let mut job=egui::text::LayoutJob::simple(text.to_owned(),font,ink,rect.width().max(1.0));
    job.wrap.max_rows=max_rows;
    job.wrap.break_anywhere=true;
    let galley=ui.fonts_mut(|fonts|fonts.layout_job(job));
    let left=if centered{rect.center().x-galley.size().x*0.5}else{rect.left()};
    let origin=egui::pos2(left,rect.center().y-galley.size().y*0.5);
    let clipped=galley.elided||galley.size().x>rect.width()||galley.size().y>rect.height();
    ui.painter().with_shared_clip(rect.intersect(ui.clip_rect())).galley(origin,galley,ink);
    clipped
}

pub(crate) fn search_result_row(ui:&mut Ui,postcode:&str,building:&str,similar:bool,
    lines:&[SearchResultLine<'_>],enabled:bool,first:bool)->Vec<egui::Response>{
    let width=ui.available_width().max(1.0);
    let (rect,_)=ui.shared_allocate_exact_size(Vec2::new(width,search_result_height(lines.len(),similar)),Sense::hover());
    let pad=theme::SPACE_8.min(width*0.045);
    let zip_width=64.0_f32.min(width*0.25);
    let building_width=(width*0.22).clamp(48.0,164.0).min(width*0.30);
    let zip=Rect::from_min_max(rect.min+Vec2::new(pad,pad),
        egui::pos2(rect.left()+pad+zip_width,rect.bottom()-pad));
    let building_rect=Rect::from_min_max(egui::pos2(rect.right()-building_width,rect.top()+pad),
        rect.max-Vec2::new(pad,pad));
    let left=zip.right()+pad;
    let divider=building_rect.left()-pad;
    let right=(divider-pad).max(left);
    let value=theme::text_ink(theme::TextRole::Value,theme::TextState::Normal);
    let secondary=theme::text_ink(theme::TextRole::Metadata,theme::TextState::Normal);
    let targets=lines.iter().enumerate().map(|(index,line)|{
        let top=rect.top()+pad+index as f32*ADDRESS_RESULT_LINE;
        let bottom=top+ADDRESS_RESULT_LINE;
        let hit=if index==0{rect}else{Rect::from_min_max(
            egui::pos2(left-pad,top),egui::pos2(divider,if !similar&&index+1==lines.len(){rect.bottom()}else{bottom}))};
        ui.interact(hit,line.id,if enabled{Sense::click()}else{Sense::hover()})
    }).collect::<Vec<_>>();
    // These are alternate forms of one search result: their click targets
    // remain separate, but the row has one hover surface behind all columns.
    if enabled && targets.iter().any(|response|response.contains_pointer()){
        crate::highlight::paint(ui,rect,crate::highlight::Geometry::TableRow,crate::highlight::Role::RowHover);
    }
    let mut responses=Vec::with_capacity(lines.len());
    for (index,(line,response)) in lines.iter().zip(targets).enumerate(){
        let top=rect.top()+pad+index as f32*ADDRESS_RESULT_LINE;
        let bottom=top+ADDRESS_RESULT_LINE;
        if line.selected{
            crate::highlight::paint(ui,response.rect,crate::highlight::Geometry::TableRow,crate::highlight::Role::Selected);
        }else if enabled&&response.has_focus(){
            crate::highlight::paint_outline(ui.painter(),response.rect,crate::highlight::Geometry::TableRow,crate::highlight::Role::Focus);
        }
        let text_rect=Rect::from_min_max(egui::pos2(left,top),egui::pos2(right,bottom));
        let text=if line.primary{std::borrow::Cow::Borrowed(line.address)}
            else{std::borrow::Cow::Owned(format!("{}  {}",line.caption,line.address))};
        let overflow=paint_search_result_text(ui,text_rect,&text,
            if line.primary{typography::address_detail_primary_font()}else{typography::body_font()},
            if line.primary{value}else{secondary},1,false);
        responses.push(overflow_tooltip(response,overflow,&text));
    }
    if !first{crate::table::paint_management_table_row_rule(ui.painter(),
        Rect::from_min_max(rect.min-Vec2::new(0.0,1.0),egui::pos2(rect.right(),rect.top())));}
    let build_divider=Rect::from_min_max(egui::pos2(divider,building_rect.top()),egui::pos2(divider,building_rect.bottom()));
    ui.painter().vline(build_divider.left(),build_divider.y_range(),ui.visuals().widgets.noninteractive.bg_stroke);
    let _=paint_search_result_text(ui,zip,postcode,typography::body_font(),value,1,true);
    if similar{
        let note=Rect::from_min_max(egui::pos2(left,rect.bottom()-pad-ADDRESS_RESULT_LINE),
            egui::pos2(right,rect.bottom()-pad));
        let _=paint_search_result_text(ui,note,"유사한 주소",typography::metadata_font(),secondary,1,false);
    }
    if !building.is_empty(){
        let overflow=paint_search_result_text(ui,building_rect,building,typography::body_font(),value,2,false);
        if overflow{
            let response=ui.interact(building_rect,ui.id().with((lines[0].id,"building")),Sense::hover());
            let _=overflow_tooltip(response,true,building);
        }
    }
    responses
}

#[cfg(test)]
#[test]
fn address_result_hover_spans_all_columns_without_merging_hit_targets(){
    let ctx=crate::ui_test_support::test_context();
    let screen=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(600.0,400.0));
    let road=egui::Id::new("hover-test-road");
    let parcel=egui::Id::new("hover-test-parcel");
    let draw=|events|{
        ctx.run(egui::RawInput{screen_rect:Some(screen),events,..Default::default()},|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                ui.set_width(460.0);
                let lines=[
                    SearchResultLine{id:road,caption:"Road",address:"Street 12",selected:false,primary:true},
                    SearchResultLine{id:parcel,caption:"Parcel",address:"Lot 34",selected:false,primary:false},
                ];
                search_result_row(ui,"00123","Building",false,&lines,true,true);
            });
        })
    };
    draw(vec![]);
    let row=ctx.read_response(road).unwrap().rect;
    let parcel_hit=ctx.read_response(parcel).unwrap().rect;
    assert!(parcel_hit.width()<row.width());
    let fill=crate::highlight::palette(crate::highlight::Role::RowHover).fill.unwrap();
    for pos in [parcel_hit.center(),egui::pos2(row.left()+20.0,row.center().y),
        egui::pos2(row.right()-20.0,row.center().y)]{
        draw(vec![egui::Event::PointerMoved(pos)]);
        let rendered=draw(vec![]);
        assert!(rendered.shapes.iter().any(|shape|matches!(&shape.shape,egui::Shape::Rect(r)
            if r.fill==fill && r.rect.width()>=row.width()-2.0 && r.rect.height()>=row.height()-2.0)));
    }
}

/// Shared management page viewport; no reserved footer or detached actions.
pub(crate) fn management_scroll_page<R>(ui:&mut Ui,id:impl std::hash::Hash,body:impl FnOnce(&mut Ui)->R)->R{
    let height=ui.available_height().max(1.0);
    crate::scrollbar::apply_management_scroll_role(ui,crate::scrollbar::ManagementScrollRole::Standard);
    scroll_area(ScrollAxes::Vertical).id_salt(id)
        .max_height(height).auto_shrink([false,false]).show(ui,body).inner
}

/// One-line status slot for state-dependent text. It always reserves the
/// same width and height; long messages are clipped visually and remain
/// available in the hover tooltip. Use a fixed-height row for action controls.
pub(crate) fn fixed_status_slot(
    ui:&mut Ui,width:f32,height:f32,display:Option<&str>,
    tooltip:Option<&str>,color:Color32,
)->Rect{
    let width=width.min(ui.available_width()).max(0.0);
    let (rect,())=fixed_row(
        ui,Vec2::new(width,height),Layout::left_to_right(Align::Center),
        |slot|{
            if let Some(text)=display.filter(|text|!text.trim().is_empty()){
                let label=typography::status(text,color);
                let natural=egui::WidgetText::from(label.clone()).into_galley(
                    slot,Some(egui::TextWrapMode::Extend),f32::INFINITY,egui::TextStyle::Body);
                let overflow=text_exceeds_rect(natural.size(),slot.available_rect_before_wrap().intersect(slot.clip_rect()));
                let response=slot.add(if tooltip.is_some(){
                    truncated_label_for_explicit_tooltip(label)
                }else{truncated_label(label)});
                if let Some(tooltip)=tooltip{
                    let detail=if color==theme::message_ink(theme::MessageInkRole::Danger){
                        crate::user_error::display("status",tooltip)
                    }else{std::borrow::Cow::Borrowed(tooltip)};
                    overflow_tooltip(response,overflow,detail.as_ref());
                }
            }
        }
    );
    rect
}

/// Management metadata/error lines own their height, width and ink.
pub(crate) fn management_status_line(
    ui:&mut Ui,display:Option<&str>,tooltip:Option<&str>,has_error:bool,
)->Rect{
    let ink=if has_error{theme::message_ink(theme::MessageInkRole::Danger)}
        else{theme::text_ink(theme::TextRole::Metadata,theme::TextState::Normal)};
    fixed_status_slot(ui,ui.available_width(),typography::METADATA_LINE_HEIGHT,display,tooltip,ink)
}

/// The fixed goods viewport owns its allocated rectangle. Content may
/// scroll, but an egui child reporting a larger min_rect must not grow
/// the surrounding card, overlap its footer, or shift sibling sections.
/// Reserve the parent's slot once and render the scroll area independently.
pub(crate) fn reception_goods_viewport(
    ui:&mut Ui,height:f32,content:impl FnOnce(&mut Ui)
){
    if let Some(mut child)=reception_fixed_viewport(ui,height,"reception-goods-viewport"){
        child.spacing_mut().item_spacing.y=0.0;
        content(&mut child);
    }
}

/// Shared detached viewport geometry. Distinct caller IDs and spacing
/// policies are deliberately retained; a child cannot reflow its parent.
fn reception_fixed_viewport(ui:&mut Ui,height:f32,id:&'static str)->Option<Ui>{
    let size=Vec2::new(ui.available_width().max(0.0),height.max(0.0));
    let (rect,_)=ui.shared_allocate_exact_size(size,Sense::hover());
    let rect=aligned_rect(rect);
    if !rect.is_positive(){return None;}
    let mut child=ui.new_child(UiBuilder::new().id_salt(id)
        .aligned_max_rect(rect).layout(Layout::top_down(Align::Min)));
    child.restrict_shared_clip(rect);
    child.apply_shared_width(CardWidthPolicy::Fixed,rect.width());
    set_fixed_height(&mut child,rect.height());
    Some(child)
}

/// Review and recipient content scroll within the reserved body without
/// enlarging their fixed section frames. The actual remaining height wins.
pub(crate) fn reception_section_scroll(
    ui:&mut Ui,section_height:f32,id_salt:impl std::hash::Hash,
    content:impl FnOnce(&mut Ui),
){
    let height=docked_section_body_height(section_height)
        .min(ui.available_height().max(0.0));
    if let Some(mut child)=reception_fixed_viewport(ui,height,"reception-section-viewport"){
        let _body = scroll_area(ScrollAxes::Vertical).id_salt(id_salt)
            .max_height(height).auto_shrink([false,false]).show(&mut child,content);
        #[cfg(test)] {
            crate::ui_test_support::record("reception section viewport",_body.inner_rect);
            if _body.content_size.y>_body.inner_rect.height()+f32::EPSILON{
                crate::ui_test_support::record("reception section vertical overflow",_body.inner_rect);
            }
        }
    }
}

/// Docked reception goods own their fixed viewport; the manual worksheet
/// scrolls its complete card stack instead. Both use the same item table
/// spacing and minimum-width rules without introducing another child ID.
fn reception_items_body(ui:&mut Ui,width:f32,exact_width:bool){
    if exact_width{ui.apply_shared_width(CardWidthPolicy::Fixed,width);}else{ui.apply_shared_width(CardWidthPolicy::FillAvailable,width);}
    ui.spacing_mut().item_spacing.y=0.0;
}

pub(crate) fn reception_worksheet_items_body(ui:&mut Ui){
    let width=ui.available_width().max(
        theme::RECEPTION_VAT_TABLE_MIN_WIDTH+theme::RECEPTION_ITEM_REMOVE_WIDTH
    );
    reception_items_body(ui,width,false);
}

/// Preserve the established 12pt worksheet stack gap in one semantic rule.
/// Docked panes retain their independent draggable splitter instead.
pub(crate) const RECEPTION_STACKED_CARD_GAP:f32=theme::SPACE_12;

pub(crate) struct ReceptionGoodsColumns{pub editable:bool,pub vat:bool}
impl From<bool> for ReceptionGoodsColumns{
    fn from(editable:bool)->Self{Self{editable,vat:false}}
}
pub(crate) fn reception_docked_goods_scroll(
    ui:&mut Ui,section_height:f32,id_salt:impl std::hash::Hash,
    columns:impl Into<ReceptionGoodsColumns>,content:impl FnOnce(&mut Ui,&crate::table::ReceptionInlineRail)
){
    let ReceptionGoodsColumns{editable,vat}=columns.into();
    ui.spacing_mut().item_spacing.y=0.0;
    ui.spacing_mut().scroll=crate::scrollbar::management_table_scroll_style();
    let height=docked_section_body_height(section_height)
        .min(ui.available_height().max(0.0));
    reception_goods_viewport(ui,height,|area|{
        let minimum=theme::RECEPTION_ITEMS_MIN_TABLE_WIDTH+
            if editable{theme::RECEPTION_ITEM_REMOVE_WIDTH}else{0.0}
            +if vat{theme::RECEPTION_VAT_COLUMN_WIDTH}else{0.0};
        // Reserve the shared rail once against the outer viewport, whether
        // visible or hidden. Header, rows and freight controls must not
        // change horizontal coordinates when vertical overflow changes.
        let width=management_table_data_width(
            area.available_width(),area.spacing().scroll.allocated_width(),minimum
        );
        let rail=crate::table::ReceptionInlineRail::new(area,area.spacing().scroll.allocated_width());
        // As with management tables, narrow layouts reserve both rails
        // so the rightmost data cell stays reachable by horizontal scroll.
        crate::table::management_fixed_table_scroll_area(area,width)
            .id_salt(id_salt).max_height(height).auto_shrink([false,false])
            .show(area,|items|{
                reception_items_body(items,width,true);
                content(items,&rail);
            });
    });
}

/// Use the same 8/1/8pt clearance as the reception section header.
pub(crate) fn reception_message_footer_gap(ui:&mut Ui){
    crate::ui_primitives::section_divider_symmetric(ui,theme::RECEPTION_SECTION_DIVIDER_GAP);
}

/// The 6pt split interaction region is always the workspace (CANVAS)
/// between PANEL cards, including the Kakao reservation boundary.
/// Only hover/drag shows an axis cue; drag targets and saved sizing persist.
pub(crate) fn paint_dock_splitter(ui: &Ui, rect: Rect, vertical: bool, active: bool) {
    ui.painter().rect_filled(rect, 0.0, theme::surface_palette(theme::SurfaceRole::Workspace,theme::VisualState::Normal).fill);
    paint_dock_axis_line(ui, rect, vertical, active);
}

/// Paint the navigation mark and wordmark; snap sampling only, not the header slot.
pub(crate) fn paint_navigation_artwork(
    ui:&Ui,mark:(egui::TextureId,Rect),wordmark:(egui::TextureId,Rect),mark_uv_left:f32,
){
    for ((texture,rect),left) in [(mark,mark_uv_left),(wordmark,0.0)]{
        let sample=Rect::from_min_max(egui::pos2(left,0.0),egui::pos2(1.0,1.0));
        pixel_paint::paint_device_aligned_image(ui,texture,rect,sample,theme::image_tint());
    }
}

/// Pixel-exact axis line within a gutter rectangle. A 6-*physical*-pixel
/// gutter has a center between two pixels, so its normal line must occupy
/// the middle TWO pixels. A one-pixel line can only sit to one side.
/// Odd-width gutters use a single centered pixel. Hover uses the shared
/// 2pt token, adjusted only when necessary for symmetrical pixel margins.
fn paint_dock_axis_line(ui: &Ui, rect: Rect, vertical: bool, active: bool) {
    // No permanent 1-2pt splitter bar: section/card strokes are enough.
    // A thin resize cue appears only when the pointer is over its hit zone.
    if !active { return; }
    let scale=ui.ctx().pixels_per_point();
    let logical_width=if active {
        theme::DOCK_SPLITTER_HOVER_LINE
    }else{
        theme::DOCK_SPLITTER_LINE
    };
    let line=pixel_paint::centered_paint_axis_rect(rect,vertical,logical_width,scale);
    line.fill(
        ui.painter(), 0.0,
        if active { theme::border_ink(theme::BorderRole::Standard) } else { theme::border_ink(theme::BorderRole::Divider) },
    );
}

/// Repaint the complete reception splitter topology in ONE parent layer.
/// Bridges and junctions use the SAME measured pane-divider coordinates.
/// Painting only the bridge's left junction left a visible gap where its
/// right endpoint met a vertical bar at fractional DPI scaling.
pub(crate) fn paint_dock_network(
    ui: &Ui,
    verticals: &[(Rect, bool)],
    bridges: &[(usize, usize, f32)],
) {
    // Paint each horizontal bridge only between the CENTER AXES of its
    // two vertical boundaries. Full-width junction squares used to extend
    // the horizontal rule past the vertical line and create protruding tips.
    for &(left, right, center_y) in bridges {
        if left >= verticals.len() || right >= verticals.len() { continue; }
        let x_start = verticals[left].0.center().x;
        let x_end = verticals[right].0.center().x;
        let area = Rect::from_min_max(
            egui::pos2(x_start, center_y - crate::ui_tokens::WORKSPACE_SPLITTER_WIDTH / 2.0),
            egui::pos2(x_end, center_y + crate::ui_tokens::WORKSPACE_SPLITTER_WIDTH / 2.0),
        );
        paint_dock_axis_line(ui, area, false, false);
    }
    // Draw the continuous vertical rules last. This seals T joints with
    // snapped pixels without extending the horizontal tips past the axis.
    for &(rect, highlighted) in verticals {
        paint_dock_axis_line(ui, rect, true, highlighted);
    }
}

/// Approved 59th-round Freight page heading: 12pt from the top of the
/// workspace. The workspace shell already supplies a 6pt outer gutter, so
/// only the difference is added. Reception must not call this helper.
pub(crate) fn management_page_title_top_gap(ui:&mut Ui) {
    ui.add_space((theme::MANAGEMENT_TITLE_TOP_INSET-theme::PANEL_GAP).max(0.0));
}

/// One horizontal guide for a management heading, its optional tabs,
/// top-right metadata and optional KPI strip. This affects ONLY the top
/// content; primary card outer borders keep the established full width.
pub(crate) fn management_top_content<R>(
    ui:&mut Ui, add:impl FnOnce(&mut Ui)->R
)->R{
    let output=theme::management_top_content_frame()
        .show(ui,|inset|{
            inset.apply_shared_width(CardWidthPolicy::FillAvailable,inset.available_width());
            add(inset)
        });
    #[cfg(test)]
    crate::ui_test_support::record("top content",output.response.rect);
    output.inner
}

/// One management page header owns title, optional tab viewport and rhythm.
/// Callers supply only labels, business state and title-side controls.
/// Title-only pages may wrap scope selectors, but never get fake tabs.
pub(crate) fn management_page_header<R>(
    ui:&mut Ui,title:&str,labels:&[(&str,bool,bool)],extras:impl FnOnce(&mut Ui)->R
)->(Option<usize>,Rect,R){
    let old_gap=ui.spacing().item_spacing.y;
    crate::ui_primitives::apply_explicit_vertical_spacing(ui);
    management_page_title_top_gap(ui);
    let (title_rect,result)=management_top_content(ui,|top|{
        if labels.is_empty(){
            let row=top.horizontal_wrapped(|heading|{
                geometry::reserve_min_height(heading,theme::ACTION_STANDARD_HEIGHT);
                heading.label(typography::page_heading(title));
                extras(heading)
            });
            (row.response.rect,row.inner)
        }else{
            let width=top.available_width();
            fixed_row(top,Vec2::new(width,theme::ACTION_STANDARD_HEIGHT),
                Layout::left_to_right(Align::Center),|heading|{
                    heading.label(typography::page_heading(title));
                    extras(heading)
                })
        }
    });
    let selected=if labels.is_empty(){None}else{
        ui.add_space(theme::MANAGEMENT_TITLE_TAB_GAP);
        management_top_content(ui,|top|{
            let width=top.available_width();
            scroll_area(ScrollAxes::Horizontal).id_salt(("management-page-tabs",title))
                .max_width(width).auto_shrink([false,true])
                .show(top,|tabs|crate::button::page_tabs(tabs,labels)).inner
        })
    };
    ui.add_space(theme::MANAGEMENT_HEADER_CONTENT_GAP);
    #[cfg(test)]
    crate::ui_test_support::record("management header exit",Rect::from_min_size(ui.cursor().min,Vec2::ZERO));
    ui.spacing_mut().item_spacing.y=old_gap;
    (selected,title_rect,result)
}

/// C-approved dual-master toolbar alignment contract:
/// right-aligned search/date/bulk controls end at the PRIMARY CARD'S inner
/// right edge. The scrollbar gutter belongs only to table headers and rows.
/// Slot height/vertical stacking may differ by screen, but not its right edge.
/// Returns egui logical-point coordinates; convert to device pixels with
/// Context::pixels_per_point() when reporting runtime measurements.
pub(crate) fn management_toolbar_trailing_rect(
    toolbar:Rect,desired_width:f32,top_offset:f32,height:f32
)->Rect {
    debug_assert!(desired_width.is_finite() && desired_width>=0.0);
    debug_assert!(top_offset.is_finite() && top_offset>=0.0);
    debug_assert!(height.is_finite() && height>=0.0);
    debug_assert!(top_offset+height<=toolbar.height()+0.01,
        "trailing controls must stay within the reserved toolbar");
    let width=desired_width.min(toolbar.width()).max(0.0);
    let rect=Rect::from_min_size(
        egui::pos2(toolbar.right()-width,toolbar.top()+top_offset),
        Vec2::new(width,height)
    );
    debug_assert!((rect.right()-toolbar.right()).abs()<0.01,
        "management toolbar trailing edge must match the card's inner right edge");
    rect
}

/// Shared source-card geometry, reserving the same chrome across stages.
pub(crate) fn reception_source_client_rect(body:Rect)->Rect{
    let gap=theme::SPACE_8;
    // The section divider already owns the leading clearance. Reserve only
    // the card-to-document, document-to-action and final action gaps.
    let height=(body.height()-3.0*gap-theme::ACTION_STANDARD_HEIGHT)
        .max(0.0).min(theme::ACTION_STANDARD_HEIGHT+2.0*gap);
    Rect::from_min_size(body.min,Vec2::new(body.width(),height))
}

/// Shared item-table to freight-group transition; call once per group,
/// not for every dispatch origin.
pub(crate) fn reception_items_to_freight_gap(ui:&mut Ui){
    ui.add_space(theme::RECEPTION_ITEMS_TO_FREIGHT_GAP);
}

/// Fixed toolbar slots own alignment, width and clipping; callers supply controls.
/// Retain existing IDs so editing focus and popup state survive the migration.
pub(crate) fn management_toolbar_slot<R>(
    ui:&mut Ui,id:impl std::hash::Hash,rect:Rect,layout:Layout,
    clip:bool,fixed_height:bool,draw:impl FnOnce(&mut Ui)->R
)->R{
    toolbar_slot(ui,id,rect,layout,clip,fixed_height,true,draw)
}
fn toolbar_slot<R>(ui:&mut Ui,id:impl std::hash::Hash,rect:Rect,layout:Layout,
    clip:bool,fixed_height:bool,enabled:bool,draw:impl FnOnce(&mut Ui)->R)->R{
    let rect=aligned_rect(rect);
    let mut builder=UiBuilder::new().id_salt(id).aligned_max_rect(rect).layout(layout);
    if !enabled{builder=builder.disabled();}
    ui.scope_builder(builder,|slot|{
        if clip{slot.restrict_shared_clip(rect.intersect(slot.clip_rect()));}
        slot.apply_shared_width(CardWidthPolicy::Fixed,rect.width());
        if fixed_height{set_fixed_height(slot,rect.height());}
        draw(slot)
    }).inner
}
/// Freight master keeps both slots inside the card's inner edge. Filtering
/// runs between the search and bulk draws; never nest an enabled UI scope.
pub(crate) fn freight_assignment_toolbar_slot<R>(ui:&mut Ui,toolbar:Rect,part:ToolbarPart,
    enabled:bool,draw:impl FnOnce(&mut Ui)->R)->R{
    let width=toolbar.width().max(0.0);
    let bulk_width=500.0_f32.min(width);
    let (id,rect,layout)=match part{
        ToolbarPart::Search=>("freight-assignment-search-toolbar",
            Rect::from_min_size(toolbar.left_top(),Vec2::new((width-bulk_width-theme::SPACE_12).max(0.0),toolbar.height())),
            Layout::left_to_right(Align::Center)),
        ToolbarPart::Actions=>("freight-assignment-bulk-toolbar",
            management_toolbar_trailing_rect(toolbar,bulk_width,0.0,toolbar.height()),
            Layout::right_to_left(Align::Center)),
    };
    toolbar_slot(ui,id,rect,layout,true,true,enabled,|slot|{
        apply_spacing_role(slot,SpacingRole::ToolbarInput);
        draw(slot)
    })
}
#[derive(Clone,Copy)]
pub(crate) enum ToolbarPart{Search,Actions}
/// Existing management roles; the screen cannot replace their geometry.
#[derive(Clone,Copy)]
pub(crate) enum ToolbarRole{Client,Category,FilePath}
struct ToolbarPair{
    search_id:&'static str,actions_id:&'static str,
    narrow_search_id:&'static str,narrow_actions_id:&'static str,
    stack_width:f32,search_max:f32,actions_width:f32,
    narrow_actions_first:bool,actions_rtl:bool,clip:bool,
}
pub(crate) fn management_toolbar_pair(ui:&mut Ui,role:ToolbarRole,
    mut draw:impl FnMut(&mut Ui,ToolbarPart)){
    let focus_action_width=if matches!(role,ToolbarRole::Category){
        let standard=theme::ButtonRole::Standard;
        let primary=theme::ButtonRole::Primary;
        let action_width=crate::button::navigation_intrinsic_width(ui,"+ 하위 분류 추가",primary)
            +crate::button::navigation_intrinsic_width(ui,"선택 분류 편집",standard)
            +crate::checkbox::checkbox_inline_width(ui,"집중 탐색")
            +3.0*theme::SPACE_8;
        (action_width-theme::CATALOG_MAP_TOOLBAR_ACTIONS_WIDTH)
            .max(theme::INPUT_HEIGHT*3.0+theme::SPACE_12+theme::SPACE_16)
    }else{0.0};
    let policy=match role{
        ToolbarRole::Client=>ToolbarPair{
            search_id:"client-master-search-toolbar",actions_id:"client-master-actions-toolbar",
            narrow_search_id:"client-master-search-narrow",narrow_actions_id:"client-master-actions-narrow",
            stack_width:theme::MANAGEMENT_CLIENT_TOOLBAR_STACK_WIDTH,search_max:f32::INFINITY,
            actions_width:theme::MANAGEMENT_TOOLBAR_ACTIONS_WIDTH,narrow_actions_first:false,actions_rtl:false,clip:true,
        },
        ToolbarRole::Category=>ToolbarPair{
            search_id:"category-map-search-toolbar",actions_id:"category-map-actions-toolbar",
            narrow_search_id:"category-map-search-narrow",narrow_actions_id:"category-map-actions-narrow",
            stack_width:theme::CATALOG_MAP_TOOLBAR_STACK_WIDTH+focus_action_width,
            search_max:theme::CATALOG_SEARCH_WIDTH,
            actions_width:theme::CATALOG_MAP_TOOLBAR_ACTIONS_WIDTH+focus_action_width,
            narrow_actions_first:true,actions_rtl:true,clip:false,
        },
        ToolbarRole::FilePath=>ToolbarPair{
            search_id:"settings-path",actions_id:"settings-path-actions",
            narrow_search_id:"settings-path-narrow",narrow_actions_id:"settings-path-actions-narrow",
            stack_width:theme::MANAGEMENT_EXCEL_TOOLBAR_ACTIONS_WIDTH+theme::MANAGEMENT_SEARCH_MIN_WIDTH+theme::SPACE_12,
            search_max:f32::INFINITY,actions_width:theme::MANAGEMENT_EXCEL_TOOLBAR_ACTIONS_WIDTH,
            narrow_actions_first:false,actions_rtl:true,clip:true,
        },
    };
    // File controls have an existing extra-narrow wrapping fallback.
    if matches!(role,ToolbarRole::FilePath)&&ui.available_width()<policy.actions_width{
        draw(ui,ToolbarPart::Search);
        ui.with_layout(Layout::right_to_left(Align::Center).with_main_wrap(true),|slot|draw(slot,ToolbarPart::Actions));
        return;
    }
    let width=ui.available_width().max(1.0);
    let actions_layout=if policy.actions_rtl{Layout::right_to_left(Align::Center)}
        else{Layout::left_to_right(Align::Center)};
    if width<policy.stack_width{
        let parts=if policy.narrow_actions_first{[ToolbarPart::Actions,ToolbarPart::Search]}
            else{[ToolbarPart::Search,ToolbarPart::Actions]};
        for (index,part) in parts.into_iter().enumerate(){
            if index>0{ui.add_space(theme::SPACE_8);}
            let (rect,_)=ui.shared_allocate_exact_size(Vec2::new(width,theme::INPUT_HEIGHT),Sense::hover());
            let (id,layout)=match part{
                ToolbarPart::Search=>(policy.narrow_search_id,Layout::left_to_right(Align::Center)),
                ToolbarPart::Actions=>(policy.narrow_actions_id,actions_layout.clone()),
            };
            management_toolbar_slot(ui,id,rect,layout,policy.clip,false,|slot|draw(slot,part));
        }
    }else{
        let (outer,_)=ui.shared_allocate_exact_size(Vec2::new(width,theme::INPUT_HEIGHT),Sense::hover());
        let actions=management_toolbar_trailing_rect(outer,policy.actions_width,0.0,outer.height());
        let search_width=policy.search_max.min((actions.left()-outer.left()-theme::SPACE_12).max(1.0));
        let search=Rect::from_min_size(outer.min,Vec2::new(search_width,outer.height()));
        management_toolbar_slot(ui,policy.search_id,search,Layout::left_to_right(Align::Center),policy.clip,false,|slot|draw(slot,ToolbarPart::Search));
        management_toolbar_slot(ui,policy.actions_id,actions,actions_layout,policy.clip,false,|slot|draw(slot,ToolbarPart::Actions));
    }
}

/// Workspace pane allocation is independent of its card contents. Some
/// reception panes intentionally fit their existing inner-width policy.
pub(crate) fn workspace_pane<R>(ui:&mut Ui,width:f32,height:f32,fixed_width:bool,
    draw:impl FnOnce(&mut Ui)->R)->R{
    ui.shared_allocate_ui_with_layout(Vec2::new(width,height),Layout::top_down(Align::Min),|pane|{
        if fixed_width{pane.apply_shared_width(CardWidthPolicy::Fixed,width);}
        draw(pane)
    }).inner
}

/// A shared tag editor: text stays in the input until the explicit Add action.
pub(crate) struct TagBlockEdit{
    pub changed:bool,
    pub add:bool,
    pub remove:Option<String>,
}
#[derive(Clone,Copy)]
pub(crate) enum TagBlockLayout{Standard,Compact}
pub(crate) fn tag_block_editor(ui:&mut Ui,tags:&[String],input:&mut String,hint:&str,layout:TagBlockLayout)->TagBlockEdit{
    let (list_height,input_max)=match layout{
        TagBlockLayout::Standard=>(theme::INPUT_HEIGHT*2.0+theme::SPACE_8,f32::INFINITY),
        TagBlockLayout::Compact=>(theme::INPUT_HEIGHT*2.0+theme::SPACE_8,theme::SETTINGS_CLIENT_TAG_INPUT_WIDTH),
    };
    let mut remove=None;
    let mut draw_list=|ui:&mut Ui|{
        fixed_result_viewport(ui,"tag-block-list",list_height,|ui|{
            // Fixed-height chips share the same wrapping and viewport in both editors.
            ui.scope_builder(egui::UiBuilder::new()
                .layout(Layout::left_to_right(Align::Min).with_main_wrap(true)),|chips|{
                apply_spacing_role(chips,SpacingRole::TagChips);
                for tag in tags{
                    if crate::popup::removable_tag_chip(chips,tag).clicked(){
                        remove=Some(tag.clone());
                    }
                }
            });
        });
    };
    let mut draw_entry=|ui:&mut Ui|ui.horizontal(|entry|{
        apply_spacing_role(entry,SpacingRole::Toolbar);
        let width=(entry.available_width()-theme::INPUT_HEIGHT*2.5-theme::SPACE_8).min(input_max).max(60.0);
        let response=crate::input::flexible_text_field(entry,input,width,hint);
        let add=crate::button::action(entry,"추가",theme::ButtonRole::Standard,
            !input.trim().is_empty()).clicked();
        (response.changed(),add)
    }).inner;
    let (changed,add)=match layout{
        TagBlockLayout::Standard=>{
            draw_list(ui);
            draw_entry(ui)
        }
        TagBlockLayout::Compact=>{
            let entry=draw_entry(ui);
            theme::role_surface_frame(theme::SurfaceRole::Input,theme::VisualState::Normal,theme::CONTROL_RADIUS)
                .inner_margin(theme::SPACE_4 as i8).show(ui,draw_list);
            entry
        }
    };
    TagBlockEdit{changed,add,remove}
}



#[cfg(test)]
mod address_detail_hierarchy_tests{
    use super::*;

    #[test]
    fn detail_address_owns_primary_paint_and_bounded_native_editor(){
        use crate::ui_test_support::{test_context,painted_text_rects};
        let short="경기도 의정부시 경의로75번길 54";
        let long="경기도 의정부시 매우 긴 도로명 주소의 줄바꿈을 확인하기 위한 긴 기본주소 1234-56";
        for scale in [1.0,1.25,1.5,2.0]{
            for width in [660.0,420.0,200.0]{
                for (base,building,checking) in [(short,"재훈빌라",false),(long,"",true)]{
                    let ctx=test_context();
                    ctx.set_pixels_per_point(scale);
                    let mut editor=Rect::NOTHING;
                    let mut value=if checking{"101호".to_owned()}else{String::new()};
                    let screen=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(width+120.0,600.0));
                    let mut geometry=None;
                    let output=ctx.run(egui::RawInput{screen_rect:Some(screen),..Default::default()},|ctx|{
                        egui::CentralPanel::default().show(ctx,|root|{
                            fixed_row(root,Vec2::new(width,500.0),Layout::top_down(Align::Min),|ui|{
                                let (budget,button_width)=search_detail_geometry(ctx,width);
                                let (_,measured)=crate::popup::modal_flow_workspace_measured(ui,|master|{
                                    master.header("주소 검색","닫기",true);
                                    master.fixed_form_region("address detail regression",budget,|form|{
                                        let (_,response)=search_detail_form(form,"11652",base,building,None,&mut value,
                                            egui::Id::new("address detail regression"),!checking,false,false,button_width);
                                        editor=response.rect;
                                    });
                                    master.footer(|ui|{crate::button::action(ui,"취소",theme::ButtonRole::Standard,true);},
                                        |ui|{crate::button::action(ui,"적용",theme::ButtonRole::Primary,!checking);});
                                });
                                geometry=Some(measured);
                            });
                        });
                    });
                    let measured=geometry.unwrap();
                    let body=measured.body.unwrap();
                    let footer=measured.footer.unwrap();
                    assert!(body.bottom()<=footer.top()+1.0);
                    let postal=painted_text_rects(&output,"11652")[0].0;
                    let main=painted_text_rects(&output,base)[0].0;
                    assert_eq!(typography::address_detail_primary_font().size,16.0);
                    assert!(editor.width()<=body.width()+1.0&&editor.width()>0.0,"{width}/{scale}: {editor:?}");
                    assert!(postal.bottom()<=main.top()+1.0);
                    assert!(editor.bottom()<=footer.top()+1.0);
                    if !building.is_empty(){
                        let secondary=painted_text_rects(&output,building)[0].0;
                        assert!(secondary.top()>=main.bottom()-1.0 && secondary.bottom()<=editor.top()+1.0);
                        assert!((main.left()-secondary.left()).abs()<=1.0);
                    }
                    let label=painted_text_rects(&output,"상세주소")[0].0;
                    assert!(label.top()>=main.bottom()-1.0 && editor.top()>=label.bottom()-1.0);
                    assert!((editor.left()-main.left()).abs()<=1.0);
                    if width==660.0{assert!(editor.width()>500.0);}
                }
            }
        }
    }
}
