#![cfg(test)]
//! Regression tests owned by the input component.

use eframe::egui::{self,Rect,Response,Sense,Ui,Vec2};

use crate::{theme,typography};


use crate::composite_reception::{reception_recipient_fields,reception_total_footer};


use crate::display_format::{display_won,display_money_number};

use crate::ui_test_support::{test_context,assert_layout_rects_invariant};
// Composite widgets import primitive renderers from their owning modules.





use crate::input::{FieldKind,field,parse_money_input,money_edit_text,management_date_text_field,multiline_text_field_sized,management_search_field,reception_recipient_inline_cell_editor,reception_inline_cell_editor};
use crate::input::{reception_recipient_text_edit,reception_money_inline_cell_editor,RECEPTION_MONEY_UNIT_GAP,RECEPTION_MONEY_PENDING,money_unit_left};
use crate::input::{formatted_money_input,money_cursor_after_format,money_unit_margin,reception_money_font};



// Shared table primitives used by reception and other composite widgets.

#[cfg(test)]
mod management_date_field_contract_tests {
    #[test]
    fn order_history_date_group_uses_shared_date_text_field(){
        let source=include_str!("../order_history_manager.rs");
        let date=source.split_once("fn history_date_range_start(").unwrap().1
            .split_once("fn history_date_controls(").unwrap().0;
        assert_eq!(date.matches("crate::navigation::range_date_picker(").count(),2);
        assert!(!date.contains("TextEdit::singleline("));
        let navigation=include_str!("../navigation.rs");
        let picker=navigation.split_once("fn range_date_picker(").unwrap().1
            .split_once("fn range_date_picker_with_notice(").unwrap();
        assert!(picker.0.contains("range_date_picker_with_notice("));
        let shared=picker.1.split_once("fn excel_export_date_controls(").unwrap().0;
        assert!(shared.contains("crate::input::management_date_text_field("));
        assert!(!shared.contains("TextEdit::singleline("));
    }
}

#[cfg(test)]
mod shared_multiline_field_contract_tests {
    #[test]
    fn automatic_message_and_history_memo_use_shared_multiline_editor(){
        let messages=include_str!("../automatic_message_manager.rs");
        assert_eq!(messages.matches("crate::input::multiline_text_field_sized_with_hint(").count(),1);
        assert_eq!(messages.matches("crate::input::template_editor_surface(").count(),1);
        assert!(!messages.contains("TextEdit::multiline("));
        assert_eq!(messages.matches("crate::card::preview_surface_frame()").count(),3);
        assert!(!messages.contains("egui::Frame::new()"));
        let history=include_str!("../order_history_manager.rs");
        let memo=history.split("pub fn show_memo_modal(").nth(1).unwrap()
            .split("pub fn ").next().unwrap();
        assert!(memo.contains("crate::input::multiline_text_field("));
        assert!(!memo.contains("TextEdit::multiline("));

        let main=include_str!("../main.rs");
        let ocr=main.split("fn show_ocr_review(").nth(1).unwrap()
            .split("\n    fn ").next().unwrap();
        assert!(ocr.contains("crate::input::multiline_text_field_sized("));
        assert!(!ocr.contains("TextEdit::multiline("));
    }
}

#[cfg(test)]
mod sized_multiline_field_geometry_tests {
    use super::*;

    #[test]
    fn sized_multiline_field_keeps_the_requested_viewport(){
        let ctx=egui::Context::default();
        let mut value=String::from("OCR 검토 텍스트");
        let mut actual=Rect::NOTHING;
        let _=ctx.run(egui::RawInput::default(),|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                actual=multiline_text_field_sized(
                    ui,&mut value,true,Vec2::new(280.0,96.0),
                    typography::ocr_review_font(),
                    false,egui::Margin::same(theme::SPACE_12 as i8),1
                ).rect;
            });
        });
        assert_eq!(actual.size(),Vec2::new(280.0,96.0));
    }
}

#[cfg(test)]
mod management_search_caret_tests {
    use super::*;

    #[test]
    fn every_management_query_surface_uses_shared_caret_policy(){
        // The list covers actual search/filter controls. Ordinary editing
        // of product names, client tags, dates, addresses, memo text, etc.
        // remains a native click-position TextEdit.
        let surfaces=[
            ("freight",include_str!("../freight_manager.rs"),2),
            ("products",include_str!("../product_manager.rs"),1),
            ("clients",include_str!("../client_manager.rs"),1),
            ("excel",include_str!("../excel_manager.rs"),1),
            ("order history",include_str!("../order_history_manager.rs"),1),
            // Responsive category toolbar shares a single search callback;
            // model-group membership uses the shared product picker.
            ("categories",include_str!("../category_manager.rs"),1),
            ("model groups",include_str!("../model_group_manager.rs"),1),
            ("aliases",include_str!("../alias_manager.rs"),1),
            ("automatic messages",include_str!("../automatic_message_manager.rs"),1),
            ("brands",include_str!("../brand_manager.rs"),1),
            ("category picker",include_str!("../category_dropdown.rs"),1),
            ("client chooser",include_str!("../client_chooser.rs"),1),
        ];
        for (screen,source,expected) in surfaces {
            let count=source.matches("crate::input::management_search_field(").count();
            assert_eq!(count,expected,"{screen} query did not use the shared field");
        }
        let categories=include_str!("../category_manager.rs");
        assert!(categories.contains("crate::ui_layout::management_toolbar_pair("));
        let models=include_str!("../model_group_manager.rs");
        assert!(models.contains("ProductManager::new_reference_selection("));
        assert!(models.contains("picker.show_selection_modal(ctx,rect,\"model-group-product-picker\")"));
        // Manual classification uses the same product selector, not a
        // separate screen-local query or a second product search implementation.
        let manual=include_str!("../manual_workspace.rs");
        assert!(manual.contains(".show_selection_modal("));
        let products=include_str!("../product_manager.rs");
        let chooser=products.split("pub fn show_selection_modal(").nth(1).unwrap()
            .split("pub fn refresh(").next().unwrap();
        assert!(chooser.contains("show_catalog_surface("));
        // Search-tag entry is an editor, not a query field.
        let clients=include_str!("../client_manager.rs");
        let layout=include_str!("../ui_layout.rs");
        assert!(clients.contains("crate::ui_layout::tag_block_editor("));
        assert!(layout.contains("flexible_text_field("));
        assert!(clients.contains("crate::input::compact_text_field(line,&mut value,"));
        assert!(clients.contains("crate::input::phone_field(line,&mut value,"));
    }

    #[test]
    fn clicking_existing_query_resumes_at_the_end_not_the_first_character(){
        fn draw(
            ctx:&egui::Context,raw:egui::RawInput,query:&mut String
        )->(Rect,egui::Id){
            let mut measured=None;
            let _=ctx.run(raw,|ctx|{
                egui::CentralPanel::default().show(ctx,|ui|{
                    ui.set_width(320.0);
                    let response=management_search_field(
                        ui,query,240.0,"모델명 / 상품명 검색"
                    );
                    measured=Some((response.rect,response.id));
                });
            });
            measured.expect("search input rendered")
        }
        let ctx=egui::Context::default();
        let mut query="709".to_owned();
        let mut input=egui::RawInput::default();
        input.screen_rect=Some(Rect::from_min_size(
            egui::Pos2::ZERO,Vec2::new(360.0,180.0)
        ));
        let (rect,field_id)=draw(&ctx,input,&mut query);
        let pointer=egui::pos2(rect.left()+8.0,rect.center().y);
        draw(&ctx,egui::RawInput{
            events:vec![
                egui::Event::PointerMoved(pointer),
                egui::Event::PointerButton{
                    pos:pointer,button:egui::PointerButton::Primary,
                    pressed:true,modifiers:egui::Modifiers::NONE
                },
            ],
            ..Default::default()
        },&mut query);
        draw(&ctx,egui::RawInput{
            events:vec![egui::Event::PointerButton{
                pos:pointer,button:egui::PointerButton::Primary,
                pressed:false,modifiers:egui::Modifiers::NONE
            }],
            ..Default::default()
        },&mut query);
        let state=egui::TextEdit::load_state(&ctx,field_id)
            .expect("search edit state after click");
        let range=state.cursor.char_range().expect("search caret after click");
        assert_eq!(range.primary.index,3);
        assert_eq!(range.secondary.index,3);
        assert_eq!(query,"709");
    }
    #[test]
    fn unicode_search_cursor_end_uses_character_index_not_bytes(){
        let ctx=egui::Context::default();
        let mut value="보면대709".to_owned();
        let mut id=None;
        let _=ctx.run(egui::RawInput::default(),|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                id=Some(management_search_field(
                    ui,&mut value,240.0,"검색"
                ).id);
            });
        });
        let id=id.unwrap();
        let mut state=egui::TextEdit::load_state(&ctx,id).unwrap();
        // The end index is 6 Unicode scalar values, not UTF-8 bytes.
        let end=value.chars().count();
        assert_eq!(end,6);
        state.cursor.set_char_range(Some(
            egui::text::CCursorRange::one(egui::text::CCursor::new(end))
        ));
        state.store(&ctx,id);
        assert_eq!(egui::TextEdit::load_state(&ctx,id).unwrap()
            .cursor.char_range().unwrap().primary.index,6);
    }
}

#[cfg(test)]
mod shared_input_rendering_tests{
    use super::*;
    use crate::input::multiline_text_field;
    use typography::{DataValueContext,DataValueKind};

    #[derive(Debug)]
    struct PaintedInput{
        rect:Rect,
        fonts:Vec<egui::FontId>,
    }
    fn collect_input(shape:&egui::Shape,value:&str,found:&mut Vec<PaintedInput>){
        match shape{
            egui::Shape::Text(text) if text.galley.text()==value=>{
                found.push(PaintedInput{
                    rect:text.galley.rect.translate(text.pos.to_vec2()),
                    fonts:text.galley.job.sections.iter()
                        .map(|section|section.format.font_id.clone()).collect(),
                });
            }
            egui::Shape::Vec(shapes)=>for shape in shapes{collect_input(shape,value,found);},
            _=>{}
        }
    }
    type InputFrame=(Response,PaintedInput,Rect,egui::FullOutput);
    fn draw_input(ctx:&egui::Context,value:&str,draw:impl FnMut(&mut Ui)->Response)->InputFrame{
        draw_input_at(ctx,value,None,draw)
    }
    fn draw_input_at(ctx:&egui::Context,value:&str,pointer:Option<egui::Pos2>,
        draw:impl FnMut(&mut Ui)->Response)->InputFrame{
        draw_input_at_dpi(ctx,value,pointer,1.0,draw)
    }
    fn draw_input_at_dpi(ctx:&egui::Context,value:&str,pointer:Option<egui::Pos2>,scale:f32,
        mut draw:impl FnMut(&mut Ui)->Response)->InputFrame{
        let mut response=None;
        let mut next=Rect::NOTHING;
        let screen=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(900.0,700.0));
        // Monitor DPI is input metadata, not an egui zoom request. On a
        // fresh context set_pixels_per_point changes zoom and begin_pass
        // replaces RawInput.screen_rect with the previous 10000pt screen.
        let mut raw=egui::RawInput{
            screen_rect:Some(screen),
            events:vec![pointer.map_or(egui::Event::PointerGone,egui::Event::PointerMoved)],
            ..Default::default()
        };
        raw.viewports.get_mut(&raw.viewport_id).expect("input fixture viewport")
            .native_pixels_per_point=Some(scale);
        let output=ctx.run(raw,|ctx|{
            assert_eq!(ctx.input(|i|i.content_rect()),screen,"input fixture logical screen");
            assert_eq!(ctx.pixels_per_point(),scale,"input fixture native DPI");
            egui::CentralPanel::default().show(ctx,|ui|{
                ui.set_width(480.0);
                response=Some(draw(ui));
                next=ui.allocate_exact_size(Vec2::new(80.0,theme::INPUT_HEIGHT),Sense::hover()).0;
            });
        });
        let mut found=Vec::new();
        for shape in &output.shapes{collect_input(&shape.shape,value,&mut found);}
        let response=response.expect("real input response");
        let ink=found.into_iter().find(|ink|response.rect.contains(ink.rect.center()))
            .unwrap_or_else(||panic!("missing rendered input value {value}"));
        (response,ink,next,output)
    }
    fn check_font(ink:&PaintedInput,font:&egui::FontId){
        assert!(!ink.fonts.is_empty());
        assert!(ink.fonts.iter().all(|actual|actual==font),
            "rendered font runs {:?} differ from {font:?}",ink.fonts);
    }
    fn check_stable(before:&InputFrame,after:&InputFrame){
        assert_layout_rects_invariant(
            &[("input",before.0.rect),("following row",before.2)],
            &[("input",after.0.rect),("following row",after.2)]
        );
        // Galley layout can round to device pixels; the control allocation
        // retains the separate, stricter 0.5pt geometry contract.
        assert!((before.1.rect.min-after.1.rect.min).length()<=1.0,
            "input text moved: {:?} -> {:?}",before.1.rect,after.1.rect);
        assert!((before.1.rect.max-after.1.rect.max).length()<=1.0,
            "input text metrics changed across focus/permission state");
    }
    // Native frames include their fill and stroke in one shape. Detect
    // both neutral and accent perimeters, not just the intended color.
    fn check_native_perimeter(frame:&InputFrame){
        fn collect(shape:&egui::Shape,clip:Rect,target:Rect,
            out:&mut Vec<(Rect,Rect,egui::StrokeKind)>){
            match shape{
                egui::Shape::Rect(s) if s.stroke.width>0.0&&
                    (s.rect.left()-target.left()).abs()<=3.0&&
                    (s.rect.right()-target.right()).abs()<=3.0&&
                    (s.rect.top()-target.top()).abs()<=3.0&&
                    (s.rect.bottom()-target.bottom()).abs()<=3.0=>{
                        out.push((s.rect,clip,s.stroke_kind));
                    }
                egui::Shape::Vec(shapes)=>for shape in shapes{collect(shape,clip,target,out);},
                _=>{}
            }
        }
        let mut found=Vec::new();
        let target=frame.0.rect;
        for paint in &frame.3.shapes{collect(&paint.shape,paint.clip_rect,target,&mut found);}
        assert_eq!(found.len(),1,"missing or duplicate native input perimeter: {target:?}");
        let (actual,clip,kind)=found[0];
        crate::ui_test_support::assert_rect_geometry("native input perimeter",actual,target,0.5);
        crate::ui_test_support::assert_rect_inside("native input perimeter clip",actual,clip,0.5);
        assert_eq!(kind,egui::StrokeKind::Inside);
    }
    #[test]
    fn shared_form_fields_keep_rendered_font_alignment_and_geometry_across_focus(){
        for (kind,value,role) in [
            (FieldKind::Text,"BD 709",None),
            (FieldKind::Address,"서울 종로구",None),
            (FieldKind::Telephone,"010-1234-5678",Some(DataValueKind::Phone)),
            (FieldKind::Quantity,"123",Some(DataValueKind::Quantity)),
            (FieldKind::Money,"12,345",Some(DataValueKind::Money)),
        ]{
            let ctx=test_context();
            let expected=role.map_or(egui::FontId::proportional(16.0),
                |role|typography::data_value_font(role,DataValueContext::Form));
            let mut margin=typography::form_input_text_margin();
            let _=ctx.run(egui::RawInput::default(),|ctx|{
                egui::CentralPanel::default().show(ctx,|ui|{
                    margin=typography::form_input_margin_for_font(ui,expected.clone(),margin);
                });
            });
            let mut draft=value.to_owned();
            let mut render=|enabled,pointer|draw_input_at(&ctx,value,pointer,|ui|field(ui,&mut draft,kind,enabled));
            let normal=render(true,None);
            check_native_perimeter(&normal);
            let _=render(true,Some(normal.0.rect.center()));
            let hovered=render(true,Some(normal.0.rect.center()));
            assert!(hovered.0.hovered(),"native form hover not exercised");
            check_native_perimeter(&hovered);
            check_stable(&normal,&hovered);
            assert_eq!(expected.size,16.0);
            check_font(&normal.1,&expected);
            assert_eq!(normal.0.rect.height(),theme::INPUT_HEIGHT);
            let right=matches!(kind,FieldKind::Quantity|FieldKind::Money);
            let inset=if right{normal.0.rect.right()-normal.1.rect.right()}
                else{normal.1.rect.left()-normal.0.rect.left()};
            let expected_inset=f32::from(if right{margin.right}else{margin.left});
            assert!((inset-expected_inset).abs()<=1.0,
                "{kind:?} alignment inset {inset} != {expected_inset}");
            let expected_y=normal.0.rect.center().y+f32::from(margin.top-margin.bottom)/2.0;
            assert!((normal.1.rect.center().y-expected_y).abs()<=1.0,
                "{kind:?} baseline does not honor shared vertical margin");
            ctx.memory_mut(|memory|memory.request_focus(normal.0.id));
            let focused=render(true,None);
            assert!(focused.0.has_focus());
            check_native_perimeter(&focused);
            check_font(&focused.1,&expected);
            check_stable(&normal,&focused);
            ctx.memory_mut(|memory|memory.surrender_focus(focused.0.id));
            let blurred=render(true,None);
            assert!(!blurred.0.has_focus());
            check_stable(&normal,&blurred);
            let disabled=render(false,None);
            assert!(!disabled.0.enabled());
            check_font(&disabled.1,&expected);
            check_stable(&normal,&disabled);
            assert_eq!(draft,value,"focus/permission changes must not edit data");
        }
        // Required inputs use one visible perimeter in every state. Keep
        // the existing DPI sweep; the address suggestion path shares the
        // same perimeter owner with one representative fractional DPI.
        for (scale,suggestion) in [(1.0,false),(1.25,false),(1.5,false),(2.0,false),(1.25,true)]{
            let ctx=test_context();
            let mut draft="검증 상호".to_owned();
            let mut render=|required,enabled,pointer|draw_input_at_dpi(&ctx,"검증 상호",pointer,scale,|ui|{
                ui.add_enabled_ui(enabled,|ui|{
                    if suggestion{
                        crate::input::suggestion_text_field_with_hint(ui,&mut draft,240.0,
                            egui::Id::new("required-address-suggestion"),false,"",required)
                    }else{crate::input::flexible_text_field_with_required(ui,&mut draft,240.0,"",required)}
                }).inner
            });
            let normal=render(false,true,None);
            let required=render(true,true,None);
            let expected=egui::Stroke::new(2.0,theme::required_input_palette().border);
            let check=|frame:&InputFrame|{
                let radius=crate::ui_test_support::assert_single_input_perimeter(
                    &frame.3,normal.0.rect,normal.0.rect,Rect::EVERYTHING,Some(expected));
                assert_eq!(radius,egui::CornerRadius::same(theme::CONTROL_RADIUS));
                check_stable(&normal,frame);
                assert_eq!(normal.0.id,frame.0.id);
            };
            check(&required);
            let _=render(true,true,Some(normal.0.rect.center()));
            let hovered=render(true,true,Some(normal.0.rect.center()));
            assert!(hovered.0.hovered());check(&hovered);
            ctx.memory_mut(|memory|memory.request_focus(normal.0.id));
            let focused=render(true,true,None);
            assert!(focused.0.has_focus());check(&focused);
            let cleared=render(false,true,None);
            assert!(cleared.0.has_focus());
            let blue=egui::Stroke::new(theme::INPUT_HIGHLIGHT_STROKE_WIDTH,
                theme::border_ink(theme::BorderRole::Focus));
            let radius=crate::ui_test_support::assert_single_input_perimeter(
                &cleared.3,required.0.rect,required.0.rect,Rect::EVERYTHING,Some(blue));
            assert_eq!(radius,egui::CornerRadius::same(theme::CONTROL_RADIUS));
            assert_eq!(blue.width,expected.width);
            check_stable(&normal,&cleared);
            ctx.memory_mut(|memory|memory.surrender_focus(normal.0.id));
            let disabled=render(true,false,None);
            assert!(!disabled.0.enabled());
            crate::ui_test_support::assert_single_input_perimeter(&disabled.3,normal.0.rect,normal.0.rect,Rect::EVERYTHING,None);
            check_stable(&normal,&disabled);
            drop(render);assert_eq!(draft,"검증 상호");
        }
        // Framed memo and sized multiline inputs have the same native
        // expansion rule; frameless template segments own no perimeter.
        for sized in [false,true]{
            let ctx=test_context();
            let mut draft="관리 메모".to_owned();
            let mut render=|pointer|draw_input_at(&ctx,"관리 메모",pointer,|ui|{
                if sized{multiline_text_field_sized(ui,&mut draft,true,Vec2::new(240.0,100.0),
                    typography::body_font(),true,typography::form_input_text_margin(),3)}
                else{multiline_text_field(ui,&mut draft,true,240.0,3,None)}
            });
            let normal=render(None);
            check_native_perimeter(&normal);
            let _=render(Some(normal.0.rect.center()));
            let hovered=render(Some(normal.0.rect.center()));
            assert!(hovered.0.hovered());
            check_native_perimeter(&hovered);
            check_stable(&normal,&hovered);
            ctx.memory_mut(|memory|memory.request_focus(normal.0.id));
            let focused=render(None);
            assert!(focused.0.has_focus());
            check_native_perimeter(&focused);
            check_stable(&normal,&focused);
        }
        // The actual shared price and freight renderers, not a duplicate
        // geometry function. Keep the approved 132pt table money width and 36pt
        // height independent of the owning column width and DPI.
        for scale in [1.0,1.25,1.5,2.0]{
            for (width,with_unit) in [(theme::PRODUCT_TABLE_PRICE_WIDTH,true),(140.0,false)]{
                let ctx=test_context();
                let mut draft="12,345".to_owned();
                let cell=std::cell::Cell::new(Rect::NOTHING);
                let mut render=|enabled,pointer|draw_input_at_dpi(&ctx,"12,345",pointer,scale,|ui|{
                    let rect=Rect::from_min_size(ui.cursor().min,Vec2::new(width,42.0));
                    cell.set(rect);
                    let clip=ui.clip_rect();
                    crate::table::worksheet_money_cell(ui,"geometry-money-cell",rect,clip,enabled,|input|{
                        if with_unit{crate::table::worksheet_money_field(input,&mut draft)}
                        else{crate::input::money_field_with_unit(input,&mut draft,true,"",theme::SPACE_8,DataValueContext::Table)}
                    })
                });
                let _=render(true,None);
                let normal=render(true,None);
                let expected=Rect::from_center_size(cell.get().center(),Vec2::new(theme::WORKSHEET_MONEY_EDITOR_WIDTH,36.0));
                crate::ui_test_support::assert_rect_geometry("money cell",normal.0.rect,expected,0.5);
                check_native_perimeter(&normal);
                let _=render(true,Some(expected.center()));
                let hovered=render(true,Some(expected.center()));
                assert!(hovered.0.hovered(),"money cell hover not exercised");
                check_native_perimeter(&hovered);
                check_stable(&normal,&hovered);
                ctx.memory_mut(|memory|memory.request_focus(normal.0.id));
                let focused=render(true,None);
                assert!(focused.0.has_focus(),"money cell focus not exercised");
                check_native_perimeter(&focused);
                check_stable(&normal,&focused);
                ctx.memory_mut(|memory|memory.surrender_focus(focused.0.id));
                let disabled=render(false,None);
                assert!(!disabled.0.enabled());
                check_stable(&normal,&disabled);
            }
        }
    }
    #[test]
    fn shared_recipient_editor_preserves_actual_text_when_linked_or_focused(){
        for (phone,value) in [(false,"김수취"),(true,"010-1234-5678"),(false,"문 앞에 놓아 주세요.")]{
            let ctx=test_context();
            let mut draft=value.to_owned();
            let expected=if phone{
                typography::data_value_font(DataValueKind::Phone,DataValueContext::Reception)
            }else{egui::FontId::proportional(16.0)};
            assert_eq!(expected,egui::FontId::proportional(16.0));
            let normal=draw_input(&ctx,value,|ui|{
                ui.add_sized(Vec2::new(260.0,theme::INPUT_HEIGHT),
                    reception_recipient_text_edit(ui,&mut draft,260.0,false,phone).interactive(false))
            });
            check_font(&normal.1,&expected);
            for active in [false,true]{
                let edited=draw_input(&ctx,value,|ui|{
                    let (cell,_)=ui.allocate_exact_size(
                        Vec2::new(260.0,theme::INPUT_HEIGHT),Sense::hover()
                    );
                    reception_recipient_inline_cell_editor(
                        ui,cell,cell,&mut draft,true,Some(cell.center()),phone,active
                    )
                });
                check_font(&edited.1,&expected);
                check_stable(&normal,&edited);
                if !active{check_native_perimeter(&edited);}
            }
            assert_eq!(draft,value);
        }
        for scale in [1.0,1.25,1.5,2.0]{
            let ctx=test_context();
            let mut draft="010-1234-5678".to_owned();
            let mut draw=|required,focus|draw_input_at_dpi(&ctx,"010-1234-5678",None,scale,|ui|{
                let (cell,_)=ui.allocate_exact_size(Vec2::new(260.0,36.0),Sense::hover());
                reception_recipient_inline_cell_editor(ui,cell,cell,&mut draft,focus,None,true,(false,required))
            });
            let initial=draw(false,true);
            let focused=draw(false,false);
            assert!(focused.0.has_focus());check_native_perimeter(&focused);
            check_stable(&initial,&focused);
            let required=draw(true,false);
            assert!(required.0.has_focus());
            crate::ui_test_support::assert_single_input_perimeter(&required.3,initial.0.rect,initial.0.rect,Rect::EVERYTHING,
                Some(egui::Stroke::new(2.0,theme::required_input_palette().border)));
            check_stable(&initial,&required);
            drop(draw);assert_eq!(draft,"010-1234-5678");
        }
    }
    #[test]
    fn recipient_read_edit_handoff_has_one_visible_perimeter(){
        use crate::highlight::{FieldHighlights,Role};
        for scale in [1.0,1.25,1.5,2.0]{
            for index in [0usize,2]{
                for (linked,required,review,expected) in [
                    (false,false,false,None),
                    (true,false,false,Some(Role::LinkedPreview)),
                    (false,false,true,Some(Role::RequiredReview)),
                    (false,true,false,Some(Role::RequiredInput)),
                    (true,true,true,Some(Role::RequiredInput)),
                    (true,false,true,Some(Role::LinkedPreview)),
                ]{
                    let ctx=test_context();
                    let value=if index==2{"010-1234-5678"}else{"검증 수취인"};
                    let mut draft=value.to_owned();
                    crate::one_touch::set(&ctx,if review{crate::one_touch::Stage::Review}else{crate::one_touch::Stage::None},false);
                    let mut draw=|editing,focus|draw_input_at_dpi(&ctx,value,None,scale,|ui|{
                        let (mut name,mut address,mut mobile,mut phone,mut note)=(
                            "검증 수취인".to_owned(),"검증 주소".to_owned(),"010-1234-5678".to_owned(),String::new(),String::new());
                        let highlights=FieldHighlights::new(
                            std::array::from_fn(|i|i==index&&linked),
                            std::array::from_fn(|i|i==index&&required),
                            std::array::from_fn(|i|i==index&&editing));
                        let responses=crate::composite_reception::reception_recipient_fields(
                            ui,&mut name,&mut address,&mut mobile,&mut phone,&mut note,highlights);
                        if editing{
                            reception_recipient_inline_cell_editor(ui,responses[index].rect,responses[index].interact_rect,&mut draft,focus,None,index==2,
                                highlights.states(index,crate::one_touch::recipient(ui,index)))
                        }else{responses[index].clone()}
                    });
                    let read=draw(false,false);
                    let target=read.0.rect;
                    let viewport=ctx.input(|i|i.content_rect());
                    crate::ui_test_support::assert_rect_inside("recipient read slot",target,viewport,0.5);
                    assert!((target.height()-36.0).abs()<=0.5);
                    let expected_stroke=expected.and_then(|role|crate::highlight::palette(role).stroke);
                    crate::ui_test_support::assert_single_input_perimeter(&read.3,target,viewport,viewport,expected_stroke);
                    let _=draw(true,true);
                    let focused=draw(true,false);
                    assert!(focused.0.has_focus(),"real overlay focus missing");
                    crate::ui_test_support::assert_rect_geometry("recipient same rect handoff",focused.0.rect,target,0.5);
                    crate::ui_test_support::assert_single_input_perimeter(&focused.3,target,viewport,viewport,
                        expected_stroke.or(Some(ctx.style().visuals.selection.stroke)));
                    ctx.memory_mut(|memory|memory.surrender_focus(focused.0.id));
                    let returned=draw(false,false);
                    crate::ui_test_support::assert_single_input_perimeter(&returned.3,target,viewport,viewport,expected_stroke);
                    crate::ui_test_support::assert_rect_geometry("recipient return",returned.0.rect,target,0.5);
                    drop(draw);assert_eq!(draft,value);
                }
            }
        }

        // Exercise the actual narrow horizontal contact-row scroll area.
        // The clip of the read child is captured independently of the editor.
        for (width,scale,role) in [(500.0,1.0,Role::LinkedPreview),(200.0,1.5,Role::RequiredInput)]{
            use crate::ui_test_support::{begin_component_geometry,finish_component_geometry,assert_rect_geometry,assert_single_input_perimeter};
            let ctx=test_context();
            let screen=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(900.0,700.0));
            let value="02-1234-5678";
            let mut draft=value.to_owned();
            let mut frame=|editing:bool,focus:bool,events:Vec<egui::Event>|{
                let mut raw=egui::RawInput{screen_rect:Some(screen),events,..Default::default()};
                raw.viewports.get_mut(&raw.viewport_id).expect("recipient scroll viewport").native_pixels_per_point=Some(scale);
                let mut read=None;
                let mut edit=None;
                begin_component_geometry();
                let output=ctx.run(raw,|ctx|{
                    assert_eq!(ctx.pixels_per_point(),scale);
                    egui::CentralPanel::default().show(ctx,|root|{
                        // Model the docked narrow pane with a real child layout
                        // and clip, not a width hint on the full central panel.
                        let bounds=Rect::from_min_size(root.available_rect_before_wrap().min,
                            Vec2::new(width,root.available_height()));
                        let clip=bounds.intersect(root.clip_rect());
                        let mut pane=root.new_child(egui::UiBuilder::new()
                            .id_salt("recipient-scroll-fixture-pane").max_rect(bounds)
                            .layout(egui::Layout::top_down(egui::Align::Min)));
                        pane.set_clip_rect(clip);
                        pane.set_width(width);
                        let ui=&mut pane;
                        assert!((ui.available_width()-width).abs()<=0.5,"fixture pane width");
                        let (mut name,mut address,mut mobile,mut phone,mut note)=
                            ("수취인".to_owned(),"주소".to_owned(),"010-0000-0000".to_owned(),value.to_owned(),String::new());
                        let highlights=FieldHighlights::new(
                            std::array::from_fn(|i|i==3&&role==Role::LinkedPreview),
                            std::array::from_fn(|i|i==3&&role==Role::RequiredInput),
                            std::array::from_fn(|i|i==3&&editing));
                        let responses=crate::composite_reception::reception_recipient_fields(
                            ui,&mut name,&mut address,&mut mobile,&mut phone,&mut note,highlights);
                        let target=&responses[3];
                        let before=ui.clip_rect();
                        if editing{
                            edit=Some(reception_recipient_inline_cell_editor(ui,target.rect,target.interact_rect,
                                &mut draft,focus,None,true,highlights.states(3,false)));
                            assert_eq!(ui.clip_rect(),before,"recipient overlay leaked parent clip");
                        }
                        read=Some(target.clone());
                    });
                });
                let samples=finish_component_geometry(screen);
                let read=read.expect("real phone read control");
                let clip=samples.iter().rev().find(|sample|sample.role=="recipient field hit"&&sample.rect==read.rect)
                    .expect("independent contact child clip").clip.intersect(screen);
                (read,edit,clip,output)
            };
            let check=|read:&Response,edit:Option<&Response>,clip:Rect,output:&egui::FullOutput|{
                let expected=read.rect.intersect(clip);
                let actual=edit.unwrap_or(read).interact_rect.intersect(screen);
                if expected.is_positive(){
                    assert_rect_geometry("scrolled phone hit",actual,expected,0.5);
                    assert_single_input_perimeter(output,read.rect,clip,screen,crate::highlight::palette(role).stroke);
                }else{
                    assert!(!actual.is_positive(),"fully hidden phone acquired a hit target");
                }
                // Compare actual glyph and surface clips against the child.
                for paint in &output.shapes{
                    let mut texts=Vec::new();
                    collect_input(&paint.shape,value,&mut texts);
                    for text in texts{
                        let visible=text.rect.intersect(paint.clip_rect).intersect(screen);
                        if visible.is_positive(){
                            assert!(expected.is_positive(),"hidden phone painted a glyph");
                            crate::ui_test_support::assert_rect_inside("scrolled phone glyph",visible,expected,0.5);
                        }
                    }
                    fn check_shapes(shape:&egui::Shape,paint_clip:Rect,screen:Rect,target:Rect,expected:Rect){
                        match shape{
                            egui::Shape::Rect(s) if (s.rect.left()-target.left()).abs()<=0.5
                                &&(s.rect.right()-target.right()).abs()<=0.5
                                &&(s.rect.top()-target.top()).abs()<=0.5
                                &&(s.rect.bottom()-target.bottom()).abs()<=0.5
                                &&(s.fill.a()>0||s.stroke.width>0.0)=>{
                                let visible=s.rect.intersect(paint_clip).intersect(screen);
                                if visible.is_positive(){
                                    assert!(expected.is_positive(),"hidden phone painted outside child");
                                    crate::ui_test_support::assert_rect_inside("scrolled phone surface",visible,expected,0.5);
                                }
                            }
                            egui::Shape::Vec(shapes)=>for shape in shapes{check_shapes(shape,paint_clip,screen,target,expected);},
                            _=>{}
                        }
                    }
                    check_shapes(&paint.shape,paint.clip_rect,screen,read.rect,expected);
                }
            };
            let _=frame(false,false,vec![]);
            let (read,_,clip,output)=frame(false,false,vec![]);
            let initial=read.rect;
            let visible=initial.intersect(clip);
            assert!(visible.width()<initial.width()-1.0,"fixture did not clip the actual phone");
            if width==200.0{assert!(!visible.is_positive(),"fixture did not hide the phone");}
            else{assert!(visible.is_positive(),"fixture did not partially show the phone");}
            check(&read,None,clip,&output);
            let (read,edit,clip,output)=frame(true,true,vec![]);
            let edit=edit.expect("actual phone overlay");
            assert_rect_geometry("scrolled same rect handoff",edit.rect,read.rect,0.5);
            check(&read,Some(&edit),clip,&output);
            ctx.memory_mut(|memory|memory.surrender_focus(edit.id));
            let (read,_,clip,output)=frame(false,false,vec![]);
            check(&read,None,clip,&output);
            let point=egui::pos2(clip.center().x,read.rect.center().y);
            let _=frame(false,false,vec![egui::Event::PointerMoved(point),
                egui::Event::MouseWheel{unit:egui::MouseWheelUnit::Point,delta:egui::vec2(-440.0,0.0),modifiers:Default::default()}]);
            let mut moved=None;
            for _ in 0..12{
                let current=frame(false,false,vec![egui::Event::PointerMoved(point)]);
                if current.0.rect.left()<initial.left()-2.0&&current.0.rect.intersect(current.2).is_positive(){
                    moved=Some(current);break;
                }
            }
            let (read,_,clip,output)=moved.expect("actual horizontal scroll did not reveal phone");
            check(&read,None,clip,&output);
            let (read,edit,clip,output)=frame(true,true,vec![]);
            check(&read,edit.as_ref(),clip,&output);
            drop(frame);
            assert_eq!(draft,value);
        }
    }
    #[test]
    fn shared_date_editor_renders_proportional_font_and_centered_value(){
        let ctx=test_context();
        let mut date="2026-11-25".to_owned();
        let initial=date.clone();
        let normal=draw_input(&ctx,&initial,|ui|
            management_date_text_field(ui,&mut date,180.0,theme::INPUT_HEIGHT,"날짜")
        );
        check_font(&normal.1,&egui::FontId::proportional(16.0));
        let margin=typography::management_date_text_margin(&ctx);
        let x=normal.0.rect.center().x+f32::from(margin.left-margin.right)/2.0;
        assert!((normal.1.rect.center().x-x).abs()<=1.0);
        let y=normal.0.rect.center().y+f32::from(margin.top-margin.bottom)/2.0;
        assert!((normal.1.rect.center().y-y).abs()<=1.0);
        ctx.memory_mut(|memory|memory.request_focus(normal.0.id));
        let focused=draw_input(&ctx,&initial,|ui|
            management_date_text_field(ui,&mut date,180.0,theme::INPUT_HEIGHT,"날짜")
        );
        assert!(focused.0.has_focus());
        check_stable(&normal,&focused);
        assert_eq!(date,initial);
    }
}

#[cfg(test)]
mod inline_first_click_caret_tests {
    use super::*;
    #[test]
    fn hangul_and_right_aligned_amount_use_native_galley_cursor(){
        let ctx=egui::Context::default();
        let mut selections=Vec::new();
        let _=ctx.run(egui::RawInput::default(),|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                for (value,numeric) in [("가나다라마바사",false),("12000",true)]{
                    let (cell,_)=ui.allocate_exact_size(
                        Vec2::new(220.0,theme::INPUT_HEIGHT),Sense::hover()
                    );
                    let click=egui::pos2(
                        if numeric{cell.right()-29.0}else{cell.left()+16.0},
                        cell.center().y
                    );
                    let mut editing=value.to_owned();
                    let response=if numeric{
                        crate::input::reception_item_numeric_editor(
                            ui,cell,&mut editing,true,Some(click),crate::input::ReceptionNumericCell::Money
                        ).0
                    }else{
                        reception_inline_cell_editor(ui,cell,&mut editing,true,Some(click))
                    };
                    let state=egui::TextEdit::load_state(ui.ctx(),response.id)
                        .expect("native caret state");
                    let range=state.cursor.char_range().expect("first caret");
                    assert_eq!(range.primary.index,range.secondary.index);
                    assert!(range.primary.index<=editing.chars().count());
                    selections.push(range.primary.index);
                }
            });
        });
        assert_eq!(selections.len(),2);
    }
}

#[cfg(test)]
mod recipient_source_reverse_hover_tests {
    use super::*;

    #[test]
    fn all_five_read_only_recipient_cells_own_hover_and_ibeam_cursor() {
        let ctx=test_context();
        let mut cells=[Rect::NOTHING;5];
        let _=ctx.run(egui::RawInput::default(),|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                ui.set_width(740.0);
                let (mut name,mut address,mut mobile,mut phone,mut note)=(
                    "김준희".to_owned(),"전라남도 순천시".to_owned(),
                    "010-1111-2222".to_owned(),"061-222-3333".to_owned(),
                    "문 앞에 놓아주세요".to_owned()
                );
                let responses=reception_recipient_fields(ui,&mut name,
                    &mut address,&mut mobile,&mut phone,&mut note,[false;5]);
                cells=responses.map(|response|response.rect);
            });
        });
        for (index,cell) in cells.iter().enumerate() {
            assert!(cell.width()>0.0 && cell.height()>0.0);
            let mut hovered=[false;5];
            let output=ctx.run(egui::RawInput{
                events:vec![egui::Event::PointerMoved(cell.center())],
                ..Default::default()
            },|ctx|{
                egui::CentralPanel::default().show(ctx,|ui|{
                    ui.set_width(740.0);
                    let (mut name,mut address,mut mobile,mut phone,mut note)=(
                        "김준희".to_owned(),"전라남도 순천시".to_owned(),
                        "010-1111-2222".to_owned(),"061-222-3333".to_owned(),
                        "문 앞에 놓아주세요".to_owned()
                    );
                    hovered=reception_recipient_fields(ui,&mut name,
                        &mut address,&mut mobile,&mut phone,&mut note,[false;5])
                        .map(|response|response.hovered());
                });
            });
            assert!(hovered[index],"recipient field {index} lost hover");
            assert_eq!(output.platform_output.cursor_icon,
                egui::CursorIcon::Text,"recipient field {index} lost I-beam cursor");
        }
    }
}

#[cfg(test)]
mod money_live_format_tests{
    use super::*;
    #[test]
    fn grouped_money_is_immediate_and_keeps_empty_or_zero(){
        for (raw,expected) in [
            ("",""),("0","0"),("100","100"),("1000","1,000"),
            ("1234567","1,234,567"),("0000100","0,000,100"),
            ("9,999","9,999"),("9007199254740991","9,007,199,254,740,991")
        ]{
            assert_eq!(formatted_money_input(raw),Some(expected.into()));
        }
        for invalid in ["-1","1.25","1e3","1 000","abc",
            "9007199254740992","9,999,999,999,999,999,999"]{
            assert_eq!(formatted_money_input(invalid),None);
        }
    }
    #[test]
    fn cursor_remapping_preserves_middle_insertions_and_selection(){
        assert_eq!(money_cursor_after_format("1000","1,000",1),1);
        assert_eq!(money_cursor_after_format("1000","1,000",2),3);
        assert_eq!(money_cursor_after_format("1000","1,000",4),5);
        assert_eq!(money_cursor_after_format("1,000","1,000",2),2);
        assert_eq!(money_cursor_after_format("1234567","1,234,567",4),5);
        let (a,b)=(money_cursor_after_format("1234567","1,234,567",2),
            money_cursor_after_format("1234567","1,234,567",6));
        assert_eq!((a,b),(3,8));
    }
    #[test]
    fn reception_money_cell_formats_without_storing_suffix_or_changing_layout(){
        let ctx=crate::ui_test_support::test_context();
        let mut amount="59000".to_owned();
        let mut observed=None;
        let _=ctx.run(egui::RawInput::default(),|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                let (cell,_)=ui.allocate_exact_size(Vec2::new(128.0,42.0),Sense::hover());
                let before=ui.available_rect_before_wrap().min;
                let response=reception_money_inline_cell_editor(ui,cell,&mut amount,true,None,false);
                observed=Some((cell,response.rect,before,ui.available_rect_before_wrap().min));
            });
        });
        let (cell,rect,before,after)=observed.unwrap();
        assert!(cell.contains(rect.min)&&cell.contains(rect.max));
        assert_eq!(before,after);
        assert_eq!(amount,"59,000");
        assert_eq!(money_edit_text(59000),amount);
        assert_eq!(parse_money_input(&amount),Some(59000));
        assert!(!amount.contains('원'));
    }
    #[test]
    fn reception_money_margin_reserves_gap_without_moving_unit(){
        let ctx=test_context();
        let _=ctx.run(egui::RawInput::default(),|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                let (margin,unit)=money_unit_margin(
                    ui,"원",reception_money_font(),theme::SPACE_8,
                    RECEPTION_MONEY_UNIT_GAP,typography::reception_cell_text_margin()
                );
                let unit_left=money_unit_left(104.0,theme::SPACE_8,unit.size().x);
                assert!(unit_left-(104.0-f32::from(margin.right))
                    >=RECEPTION_MONEY_UNIT_GAP);
                assert_eq!(margin.top,2);
                assert_eq!(margin.bottom,2);
            });
        });
    }

    #[test]
    fn reception_total_keeps_won_anchor_and_gap_for_pending_zero_and_amount(){
        fn render(total:Option<i64>,expected:&str)->(egui::Pos2,Rect){
            let ctx=test_context();
            let output=ctx.run(egui::RawInput::default(),|ctx|{
                egui::CentralPanel::default().show(ctx,|ui|{
                    ui.set_width(400.0);
                    reception_total_footer(ui,total,Some(1),"부가세 별도");
                });
            });
            let mut unit=None;
            let mut amount=None;
            for clipped in &output.shapes{
                if let egui::Shape::Text(shape)=&clipped.shape{
                    if shape.galley.text()=="원"{unit=Some(shape.pos);}
                    if shape.galley.text()==expected{
                        amount=Some(Rect::from_min_size(shape.pos,shape.galley.size()));
                    }
                }
            }
            (unit.expect("won unit must always be painted"),amount.expect("amount must be painted"))
        }
        let (anchor,pending)=render(None,RECEPTION_MONEY_PENDING);
        assert!((anchor.x-pending.right()-RECEPTION_MONEY_UNIT_GAP).abs()<=1.0);
        for (total,expected) in [(0,"0"),(3000,"3,000"),(1234567,"1,234,567")]{
            let (unit,amount)=render(Some(total),expected);
            assert_eq!(unit,anchor);
            assert!((unit.x-amount.right()-RECEPTION_MONEY_UNIT_GAP).abs()<=1.0);
        }
        assert_eq!(display_won(-1234),"-1,234원");
    }

    #[test]
    fn reception_total_review_highlights_follow_value_galleys_without_layout_drift(){
        fn render(total:i64,count:usize,review:bool)->(Vec<(String,Rect)>,Vec<Rect>){
            let ctx=test_context();
            crate::one_touch::set(&ctx,if review{crate::one_touch::Stage::Review}
                else{crate::one_touch::Stage::None},false);
            let output=ctx.run(egui::RawInput::default(),|ctx|{
                egui::CentralPanel::default().show(ctx,|ui|{
                    ui.set_width(400.0);
                    reception_total_footer(ui,Some(total),Some(count),"부가세 별도");
                });
            });
            let mut text=Vec::new();
            let mut highlights=Vec::new();
            for shape in &output.shapes{
                match &shape.shape{
                    egui::Shape::Text(t)=>text.push((t.galley.text().to_owned(),
                        Rect::from_min_size(t.pos,t.galley.size()))),
                    egui::Shape::Rect(r) if r.stroke.color==theme::one_touch_palette().border
                        =>highlights.push(r.rect),
                    _=>{}
                }
            }
            (text,highlights)
        }
        for (total,count) in [(0,1),(3_775_000,12),(123_456_789,100)]{
            let (normal,none)=render(total,count,false);
            let (review,highlights)=render(total,count,true);
            assert_eq!(normal,review,"hover must not move text");
            assert!(none.is_empty());
            assert_eq!(highlights.len(),2);
            let bounds=|value:&str|review.iter().find(|(text,_)|text==value).unwrap().1;
            let number=display_money_number(total);
            let amount=bounds(&number).union(bounds("원"));
            let count_value=bounds(&format!("{count}건"));
            for (ink,frame) in [(amount,highlights[0]),(count_value,highlights[1])]{
                assert!(frame.contains_rect(ink),"highlight must contain the entire value");
                assert!((ink.left()-frame.left()-theme::SPACE_4).abs()<0.5);
                assert!((frame.right()-ink.right()-theme::SPACE_4).abs()<0.5);
                assert!((frame.center().y-ink.center().y).abs()<0.5);
            }
            assert!(highlights[1].left()>bounds("배송").right());
            assert!(!highlights[1].intersects(bounds("부가세 별도")));
        }
    }

    #[test]
    fn grouped_display_roundtrips_through_original_native_price_parser(){
        for raw in ["1000","1234567","0","9007199254740991"]{
            let pretty=formatted_money_input(raw).unwrap();
            assert_eq!(parse_money_input(&pretty),parse_money_input(raw));
        }
    }
}


#[cfg(test)]
mod shared_input_width_rendered_geometry_tests{
    use crate::{theme,typography,input::FieldKind};
    use eframe::egui::{self,Rect,Vec2,Sense};
    use crate::ui_test_support::{test_context,assert_geometry_value,assert_rect_geometry,assert_painted_caption};
    #[test]
    fn text_input_respects_available_width_and_does_not_expand_for_content(){
        let ctx=test_context();
        for width in [240.0_f32,100.0,240.0]{
            let mut baseline:Option<(Rect,Rect)>=None;
            for (value,enabled) in [("상품",true),("상품 정보",true),("상품",false)]{
                let mut draft=value.to_owned();
                let mut actual=None;
                let output=ctx.run(egui::RawInput{
                    screen_rect:Some(Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(800.0,500.0))),
                    ..Default::default()
                },|ctx|{
                    egui::CentralPanel::default().show(ctx,|ui|{
                        ui.allocate_ui_with_layout(Vec2::new(width,160.0),egui::Layout::top_down(egui::Align::Min),|slot|{
                            slot.set_width(width);
                            slot.set_max_width(width);
                            let response=crate::input::field(slot,&mut draft,FieldKind::Text,enabled);
                            let next=slot.allocate_exact_size(Vec2::new(60.0,20.0),Sense::hover()).0;
                            actual=Some((response.rect,next));
                            assert_eq!(response.enabled(),enabled);
                        });
                    });
                });
                let (rect,next)=actual.expect("input response");
                assert_geometry_value("input","width",rect.width(),width.min(FieldKind::Text.preferred_width()),1.0);
                assert_geometry_value("input","height",rect.height(),theme::INPUT_HEIGHT,1.0);
                let ink=assert_painted_caption(&output,value,rect);
                let margin=typography::form_input_text_margin();
                assert_geometry_value("input","left inset",ink.left()-rect.left(),f32::from(margin.left),1.0);
                if let Some((old,following))=baseline{
                    assert_rect_geometry("input state",rect,old,0.5);
                    assert_rect_geometry("following widget",next,following,0.5);
                }else{baseline=Some((rect,next));}
                assert_eq!(draft,value);
            }
        }
    }
}

#[test]
fn tag_blocks_share_top_bottom_and_vertical_centers_even_when_wrapped(){
    let tags=["가상06","테스트거래처06","테스트 납품처 06","UI-SAMPLE-C06",
        "매우 긴 검색 별칭을 사용해도 고정된 높이를 유지한다"].map(str::to_owned);
    for width in [1200.0,360.0]{
        let ctx=test_context();
        let screen=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(width,500.0));
        let mut entry=String::new();
        crate::ui_test_support::TRACE.with(|trace|*trace.borrow_mut()=Some(Vec::new()));
        let output=ctx.run(egui::RawInput{screen_rect:Some(screen),..Default::default()},|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                crate::ui_layout::tag_block_editor(ui,&tags,&mut entry,"검색 태그 입력",crate::ui_layout::TagBlockLayout::Standard);
            });
        });
        let measured=crate::ui_test_support::TRACE.with(|trace|trace.borrow_mut().take().unwrap());
        let collect=|name:&str|measured.iter().filter(|(role,_)|*role==name)
            .map(|(_,rect)|*rect).collect::<Vec<_>>();
        let chips=collect("tag chip");
        let labels=collect("tag label");
        let actions=collect("tag remove");
        assert_eq!(chips.len(),tags.len());
        assert_eq!(labels.len(),chips.len());
        assert_eq!(actions.len(),chips.len());
        let close=|a:f32,b:f32|assert!((a-b).abs()<=0.5,"{a} != {b}");
        // Measure actual painted diagonals, not only the button's hit box.
        fn crosses(shape:&egui::Shape,hit:Rect,out:&mut Vec<[egui::Pos2;2]>){
            match shape{
                egui::Shape::LineSegment{points,stroke} if
                    (stroke.width-1.5).abs()<0.01 && stroke.color==theme::text_ink(theme::TextRole::Label,theme::TextState::Normal)
                    && hit.contains(points[0]) && hit.contains(points[1])=>out.push(*points),
                egui::Shape::Vec(shapes)=>for shape in shapes{crosses(shape,hit,out);},
                _=>{}
            }
        }
        assert!(crate::ui_test_support::painted_text_rects(&output,"×").is_empty());
        for index in 0..chips.len(){
            let hit=actions[index];
            let mut strokes=Vec::new();
            for clipped in &output.shapes{crosses(&clipped.shape,hit,&mut strokes);}
            assert_eq!(strokes.len(),2,"tag remove must paint exactly two diagonals");
            for [a,b] in &strokes{
                close((a.x+b.x)*0.5,hit.center().x);
                close((a.y+b.y)*0.5,hit.center().y);
                close((b.x-a.x).abs(),8.0);
                close((b.y-a.y).abs(),8.0);
            }
            assert!((strokes[0][1].y-strokes[0][0].y)*(strokes[1][1].y-strokes[1][0].y)<0.0);
            close(hit.width(),theme::MANAGEMENT_DATE_NAV_BUTTON_WIDTH);
            close(hit.height(),theme::MANAGEMENT_DATE_NAV_BUTTON_WIDTH);
            let chip=chips[index];
            close(chip.height(),34.0);
            close(chip.center().y,labels[index].center().y);
            close(chip.center().y,actions[index].center().y);
            if index>0{
                let prior=chips[index-1];
                if chip.left()>prior.left(){
                    close(chip.top(),prior.top());
                    close(chip.bottom(),prior.bottom());
                }else{
                    assert!(chip.top()>=prior.bottom()+theme::SPACE_8-0.5);
                }
            }
        }
        if width==1200.0{assert!(chips.iter().all(|r|(r.top()-chips[0].top()).abs()<=0.5));}
        else{assert!(chips.last().unwrap().top()>chips[0].top());}
    }
}
