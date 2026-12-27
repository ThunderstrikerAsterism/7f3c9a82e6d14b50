#![cfg(test)]
//! Regression tests owned by the button component.


use crate::{theme};








// Composite widgets import primitive renderers from their owning modules.




use crate::button::{management_date_segment_corners,ManagementDateSegmentEdge};






// Shared table primitives used by reception and other composite widgets.

#[cfg(test)]
mod shared_ghost_action_contract_tests {
    #[test]
    fn category_explorer_back_uses_shared_icon_action_in_header(){
        let source=include_str!("../category_dropdown.rs");
        let back=source.split("fn category_back_button(").nth(1).unwrap()
            .split("fn motion_ms(").next().unwrap();
        assert!(back.contains("crate::button::action_with_min_width("));
        assert!(back.contains("theme::ButtonRole::Standard"));
        assert!(back.contains("theme::CATEGORY_EXPLORER_BACK_WIDTH"));
        assert!(!back.contains("egui::Button::new("));

        let nav=source.split("fn crumbs_row_with_drop(").nth(1).unwrap()
            .split("impl ExplorerState").next().unwrap();
        assert!(nav.contains("category_back_button(&mut back,enabled&&!path.is_empty())"));
        assert!(nav.contains("crate::card::category_ancestor_frame()"));
        assert!(!nav.contains("egui::Frame::new()"));
        let tree=source.split("fn explorer_body(").nth(1).unwrap()
            .split("type PopupStates").next().unwrap();
        assert!(!tree.contains("category_back_button("));
        assert!(tree.contains("menu.vertical(|tree_ui|"));
    }
}

#[cfg(test)]
mod management_date_group_tests{
    use super::*;

    #[test]
    fn only_outer_date_segment_corners_are_rounded(){
        let radius=theme::CONTROL_RADIUS-1;
        let leading=management_date_segment_corners(
            ManagementDateSegmentEdge::Leading
        );
        let middle=management_date_segment_corners(
            ManagementDateSegmentEdge::Middle
        );
        let trailing=management_date_segment_corners(
            ManagementDateSegmentEdge::Trailing
        );
        assert_eq!((leading.nw,leading.ne,leading.sw,leading.se),
            (radius,0,radius,0));
        assert_eq!((middle.nw,middle.ne,middle.sw,middle.se),(0,0,0,0));
        assert_eq!((trailing.nw,trailing.ne,trailing.sw,trailing.se),
            (0,radius,0,radius));
    }

    #[test]
    fn date_segment_dimensions_fit_one_common_outer_frame(){
        let segments=theme::MANAGEMENT_DATE_NAV_BUTTON_WIDTH*2.0
            +theme::MANAGEMENT_DATE_CALENDAR_BUTTON_WIDTH+106.0;
        let outer=segments+theme::FRAME_STROKE_WIDTH*2.0;
        assert_eq!(outer-segments,2.0*theme::FRAME_STROKE_WIDTH);
        assert_eq!(theme::INPUT_HEIGHT-2.0*theme::FRAME_STROKE_WIDTH,
            theme::ACTION_STANDARD_HEIGHT);
    }
}


#[cfg(test)]
mod shared_button_rendered_geometry_tests{
    use crate::{theme,theme::ButtonRole};
    use eframe::egui::{self,Rect,Vec2,Sense};
    use crate::ui_test_support::{test_context,assert_geometry_value,assert_rect_geometry,assert_painted_caption};
    #[test]
    fn registry_action_intrinsic_width_matches_native_button(){
        for scale in [1.0_f32,1.25,1.5,1.75,2.0]{
            for (label,role,minimum) in [("수정",ButtonRole::Standard,56.0),
                ("중지",ButtonRole::Standard,56.0),("재개",ButtonRole::Standard,56.0),
                ("삭제",ButtonRole::Danger,56.0),("이관",ButtonRole::Standard,56.0),
                ("이전",ButtonRole::Standard,72.0),("긴 필수 버튼",ButtonRole::Standard,56.0)]{
                let ctx=test_context();ctx.set_pixels_per_point(scale);
                let screen=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(800.0,400.0));
                let mut baseline:Option<Rect>=None;
                for (frame,enabled) in [true,true,false,true].into_iter().enumerate(){
                    let mut actual=None;
                    let events=baseline.map_or_else(Vec::new,|r|vec![egui::Event::PointerMoved(r.center())]);
                    let output=ctx.run(egui::RawInput{screen_rect:Some(screen),events,..Default::default()},|ctx|{
                        egui::CentralPanel::default().show(ctx,|ui|{
                            let width=crate::button::registry_action_width(ui,label,role,minimum);
                            let response=crate::button::action_with_min_width(ui,label,role,enabled,width);
                            if frame==0{response.request_focus();}
                            actual=Some((width,response.rect,response.intrinsic_size));
                        });
                    });
                    let (width,rect,intrinsic)=actual.expect("native registry button");
                    assert_geometry_value(label,"native width",rect.width(),width,0.5);
                    assert!(width+0.5>=intrinsic.expect("native intrinsic size").x);
                    assert_geometry_value(label,"native height",rect.height(),theme::ACTION_STANDARD_HEIGHT,0.5);
                    assert_painted_caption(&output,label,rect);
                    if let Some(old)=baseline{assert_rect_geometry(label,rect,old,0.5);}
                    else{baseline=Some(rect);}
                }
            }
        }
    }
    #[test]
    fn action_roles_keep_caption_and_following_slot_stable_across_states(){
        for (label,role,height) in [("적용",ButtonRole::Standard,theme::ACTION_STANDARD_HEIGHT),
            ("확인",ButtonRole::Primary,theme::ACTION_PRIMARY_HEIGHT),
            ("삭제",ButtonRole::Danger,theme::ACTION_STANDARD_HEIGHT),
            ("대리발송",ButtonRole::Emphasized,theme::ACTION_STANDARD_HEIGHT),
            ("대리점 납품",ButtonRole::Emphasized,theme::ACTION_STANDARD_HEIGHT)]{
            let ctx=test_context();
            let mut baseline:Option<(Rect,Rect)>=None;
            let mut text_baseline:Option<f32>=None;
            for enabled in [true,true,false,true]{
                let mut actual=None;
                let events=baseline.map_or_else(Vec::new,|(r,_)|vec![egui::Event::PointerMoved(r.center())]);
                let output=ctx.run(egui::RawInput{
                    screen_rect:Some(Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(1920.0,1080.0))),
                    events,..Default::default()
                },|ctx|{
                    egui::CentralPanel::default().show(ctx,|ui|{
                        let response=crate::button::action_with_min_width(ui,label,role,enabled,120.0);
                        let next=ui.allocate_exact_size(Vec2::new(80.0,20.0),Sense::hover()).0;
                        assert_eq!(response.enabled(),enabled);
                        actual=Some((response.rect,next));
                    });
                });
                let (rect,next)=actual.expect("button response");
                assert_geometry_value(label,"width",rect.width(),120.0,1.0);
                assert_geometry_value(label,"height",rect.height(),height,1.0);
                assert_painted_caption(&output,label,rect);
                let screen=Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(1920.0,1080.0));
                let labels=crate::ui_test_support::painted_labels(&output,screen);
                let paint=labels.iter().find(|paint|paint.text==label).expect("visible glyph bounds");
                assert!(rect.contains_rect(paint.ink),"caption must fit its native button");
                let y=paint.baseline-rect.center().y;
                if let Some(old)=text_baseline{assert!((y-old).abs()<=0.5,"caption baseline moved");}
                else{text_baseline=Some(y);}
                if let Some((old,following))=baseline{
                    assert_rect_geometry("button state",rect,old,0.5);
                    assert_rect_geometry("following widget",next,following,0.5);
                }else{baseline=Some((rect,next));}
            }
        }
    }
}
