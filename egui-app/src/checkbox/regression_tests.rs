#![cfg(test)]
//! Regression tests owned by the checkbox component.











// Composite widgets import primitive renderers from their owning modules.











// Shared table primitives used by reception and other composite widgets.

#[cfg(test)]
mod shared_checkbox_contract_tests {
    #[test]
    fn vat_dialog_uses_shared_table_checkbox_and_popup_workspace(){
        let source=include_str!("../main.rs");
        let dialog=source.split("fn show_vat_settings(").nth(1).unwrap()
            .split("fn show_edit_history(").next().unwrap();
        let window=dialog.find("crate::popup::modal_editor_workspace(").unwrap();
        let region=dialog.find("workspace.body_region(").unwrap();
        let detail=dialog.find("crate::ui_layout::geometry::fixed_detached_row(").unwrap();
        assert!(!dialog.contains("workspace.fixed_form_region("));
        assert!(!dialog.contains("workspace.scroll_region("));
        let table=dialog.find("crate::table::registry_table_reserved_rows_with_budget(").unwrap();
        assert!(window<region&&region<detail&&detail<table);
        for role in ["vat-recipient","vat-item","vat-freight"]{
            let (before,_)=dialog.split_once(&format!("\"{role}\"")).unwrap();
            let element=before.rsplit_once("crate::checkbox::management_table_checkbox(").unwrap().1;
            assert!(!element.contains(".changed()")&&!element.contains("VatRow::"));
        }
        assert!(!dialog.contains("ui.checkbox("));
        assert!(!dialog.contains("crate::checkbox::checkbox_list_row("));
        assert!(!dialog.contains(".inner_margin("));
        assert!(!dialog.contains("egui::Checkbox::new("));
        assert!(!dialog.contains("egui::Frame::new()"));

        let client=include_str!("../client_manager.rs");
        let boolean=client.split("fn bool_edit(").nth(1).unwrap()
            .split("fn new_id(").next().unwrap();
        assert!(boolean.contains("crate::checkbox::checkbox("));
        assert!(!boolean.contains("ui.checkbox("));

        let main=include_str!("../main.rs");
        let message=main.split("fn message_section(").nth(1).unwrap()
            .split("fn ").next().unwrap();
        assert!(message.contains("crate::checkbox::checkbox("));
        assert!(!message.contains("Checkbox::new("));
        let workflow=main.split("fn show_workflow_dialog(").nth(1).unwrap()
            .split("\n    fn ").next().unwrap();
        assert!(workflow.contains("crate::checkbox::checkbox("));
        assert!(!workflow.contains("ui.checkbox("));

        // OCR learning, category transfer consent and product filtering are
        // standard checkboxes too; none may construct a local egui checkbox.
        let ocr=main.split_once("fn show_ocr_review(").unwrap().1;
        let learning=ocr.split_once("let response=crate::checkbox::checkbox(").unwrap().1;
        let learning=learning.split_once("if changed {").unwrap().0;
        assert!(learning.contains("&mut review.learned_analysis_enabled"));
        assert!(learning.contains("changed=response.changed();"));
        assert!(!main.contains("option.checkbox("));

        let category=include_str!("../category_manager.rs");
        assert!(category.contains("crate::checkbox::checkbox("));
        assert!(!category.contains("notice.checkbox("));

        let products=include_str!("../product_manager.rs");
        assert!(products.contains("crate::checkbox::checkbox("));
        assert!(products.contains("&mut self.missing"));
        assert!(!products.contains("filter.checkbox("));
    }
}


#[cfg(test)]
mod shared_checkbox_rendered_geometry_tests{
    use eframe::egui::{self,Rect,Vec2,Sense};
    use crate::{checkbox,theme};
    use crate::ui_test_support::{test_context,assert_rect_geometry,assert_rect_inside,
        assert_painted_caption,assert_geometry_value};

    #[test]
    fn checkbox_list_preserves_hit_caption_and_next_row_across_states(){
        let ctx=test_context();
        let mut baseline:Option<(Rect,Rect,Rect)>=None;
        for (checked,enabled) in [(false,true),(true,true),(true,false),(false,false)]{
            let mut value=checked;
            let mut geometry=None;
            let output=ctx.run(egui::RawInput{
                screen_rect:Some(Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(800.0,500.0))),
                ..Default::default()
            },|ctx|{
                egui::CentralPanel::default().show(ctx,|ui|{
                    let response=checkbox::checkbox_list_row(ui,"render-check", &mut value,
                        "부가세 적용",enabled,theme::INPUT_HEIGHT);
                    assert_eq!(response.enabled(),enabled);
                    let next=ui.allocate_exact_size(Vec2::new(80.0,20.0),Sense::hover()).0;
                    geometry=Some((response.rect,next));
                });
            });
            let (hit,next)=geometry.expect("checkbox geometry");
            let ink=assert_painted_caption(&output,"부가세 적용",hit);
            assert!(hit.height()<=theme::INPUT_HEIGHT+1.0);
            assert!(next.top()>=hit.bottom()-0.5);
            assert_eq!(value,checked,"drawing must not modify selection");
            if let Some((old_hit,old_ink,old_next))=baseline{
                assert_rect_geometry("checkbox hit",hit,old_hit,0.5);
                assert_rect_geometry("checkbox caption",ink,old_ink,1.0);
                assert_rect_geometry("following row",next,old_next,0.5);
            }else{baseline=Some((hit,ink,next));}
        }
        // A grouped form is intentionally denser than an independent
        // input row. Render the real native controls, not a height estimate.
        let mut previous:Option<(Vec<Rect>,Rect)>=None;
        for (checked,enabled) in [(false,true),(true,true),(true,false),(false,false)]{
            let mut values=[checked;3];
            let mut actual=None;
            let output=ctx.run(egui::RawInput{
                screen_rect:Some(Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(800.0,500.0))),
                ..Default::default()
            },|ctx|{
                egui::CentralPanel::default().show(ctx,|ui|{
                    ui.spacing_mut().interact_size.y=36.0;
                    ui.spacing_mut().item_spacing.y=8.0;
                    let hits=checkbox::compact_group(ui,|group|{
                        let mut rects=Vec::new();
                        for (value,label) in values.iter_mut().zip(["택배","직접 배송","방문 수령"]){
                            let response=checkbox::checkbox(group,value,label,enabled);
                            assert_eq!(response.enabled(),enabled);
                            rects.push(response.rect);
                        }
                        rects
                    });
                    assert_eq!(ui.spacing().interact_size.y,36.0);
                    assert_eq!(ui.spacing().item_spacing.y,8.0);
                    let next=ui.allocate_exact_size(Vec2::new(80.0,20.0),Sense::hover()).0;
                    actual=Some((hits,next));
                });
            });
            let (hits,next)=actual.expect("compact checkbox geometry");
            for (hit,label) in hits.iter().zip(["택배","직접 배송","방문 수령"]){
                assert_geometry_value("compact checkbox","height",hit.height(),24.0,0.5);
                assert_painted_caption(&output,label,*hit);
            }
            for pair in hits.windows(2){
                assert_geometry_value("compact checkbox","gap",pair[1].top()-pair[0].bottom(),4.0,0.5);
            }
            assert_geometry_value("compact checkbox","group height",hits[2].bottom()-hits[0].top(),80.0,1.0);
            assert!(next.top()>=hits[2].bottom()+7.5);
            if let Some((old_hits,old_next))=&previous{
                for (hit,old) in hits.iter().zip(old_hits){assert_rect_geometry("compact checkbox state",*hit,*old,0.5);}
                assert_rect_geometry("compact following row",next,*old_next,0.5);
            }
            previous=Some((hits,next));
            assert_eq!(values,[checked;3]);
        }
    }

    #[test]
    fn compact_choice_columns_keep_intrinsic_pitch_and_native_captions(){
        use crate::ui_layout::geometry::{CardWidthPolicy,UiWidthPolicyExt as _};
        use crate::ui_test_support::{begin_component_geometry,finish_component_geometry};
        let labels=bando_data_access::DISPATCH_FULFILLMENT_METHODS.map(|(_,label)|label);
        let ctx=test_context();
        let screen=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(900.0,600.0));
        // Empty choices reserve no area, emit no control and leave the parent unchanged.
        let _=ctx.run(egui::RawInput{screen_rect:Some(screen),..Default::default()},|ctx|{
            begin_component_geometry();
            egui::CentralPanel::default().show(ctx,|ui|{
                let before=ui.cursor();
                let bounds=ui.min_rect();
                let mut empty:[bool;0]=[];
                assert_eq!(checkbox::compact_choice_layout(ui.ctx(),ui.style(),ui.available_width(),&[]),(1,0.0,0.0));
                checkbox::compact_choice_group(ui,"empty",&mut empty,&[],true);
                assert_eq!(ui.cursor(),before);
                assert_eq!(ui.min_rect(),bounds);
            });
        });
        assert!(!finish_component_geometry(screen).iter().any(|s|s.role=="checkbox"));
        let mut wide_pitch:Option<f32>=None;
        for width in [380.0,500.0,200.0]{
            let mut baseline:Option<Vec<Rect>>=None;
            for (checked,enabled) in [(false,true),(true,true),(true,false)]{
                let mut selected=[checked;5];
                let mut expected=(0,0.0,0.0);
                let output=ctx.run(egui::RawInput{screen_rect:Some(screen),..Default::default()},|ctx|{
                    begin_component_geometry();
                    egui::CentralPanel::default().show(ctx,|ui|{
                        ui.scope(|form|{
                            form.apply_shared_width(CardWidthPolicy::Fixed,width);
                            expected=checkbox::compact_choice_layout(form.ctx(),form.style(),form.available_width(),&labels);
                            checkbox::compact_choice_group(form,"geometry-choices",&mut selected,&labels,enabled);
                        });
                    });
                });
                let samples=finish_component_geometry(screen);
                let hits=samples.iter().filter(|s|s.role=="checkbox").map(|s|s.rect).collect::<Vec<_>>();
                assert_eq!(hits.len(),5);
                let ordered=labels.iter().map(|label|{
                    let text=crate::ui_test_support::painted_text_rects(&output,label);
                    *hits.iter().find(|hit|text.iter().any(|(ink,clip)|
                        hit.expand(0.5).contains_rect(*ink)&&clip.expand(0.5).contains_rect(*ink)))
                        .expect("native checkbox caption in its own hit rect")
                }).collect::<Vec<_>>();
                if expected.0==2{
                    let pitch=ordered[1].left()-ordered[0].left();
                    assert_geometry_value("compact choice","pitch",pitch,(expected.1+theme::SPACE_8)*0.5,0.5);
                    assert!(expected.1<width,"wide choice area must not be filled");
                    if let Some(previous)=wide_pitch{assert_geometry_value("compact choice","stable pitch",pitch,previous,0.5);}
                    else{wide_pitch=Some(pitch);}
                    for row in ordered.chunks_exact(2){
                        assert_geometry_value("compact choice","row top",row[0].top(),row[1].top(),0.5);
                    }
                }else{
                    assert_eq!(expected.0,1);
                    for row in ordered.windows(2){
                        assert_geometry_value("compact choice","single column",row[0].left(),row[1].left(),0.5);
                        assert!(row[1].top()>row[0].top());
                    }
                }
                // Independent literal baseline: do not compare only two consumers of the same token.
                assert_eq!(expected.2,if expected.0==2{80.0}else{136.0});
                let bottom=ordered.iter().map(|r|r.bottom()).fold(f32::NEG_INFINITY,f32::max);
                assert_geometry_value("compact choice","reserved height",bottom-ordered[0].top(),expected.2,1.0);
                if let Some(previous)=&baseline{
                    for (old,now) in previous.iter().zip(&ordered){assert_rect_geometry("choice state",*now,*old,0.5);}
                }
                baseline=Some(ordered);
                assert_eq!(selected,[checked;5]);
            }
        }
    }

    #[test]
    fn compact_choices_wrap_long_captions_without_underreserving_rows(){
        use crate::ui_layout::geometry::{CardWidthPolicy,UiWidthPolicyExt as _};
        use crate::ui_test_support::{begin_component_geometry,finish_component_geometry,painted_text_rects};
        let ctx=test_context();
        let screen=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(900.0,1600.0));
        let labels=["택배","긴 상품 인계 방식 설명을 모두 확인합니다","두 줄\n선택 항목"];
        for width in [64.0,96.0,160.0,500.0]{
            let mut baseline:Option<Vec<Rect>>=None;
            for (checked,enabled) in [(false,true),(true,true),(true,false)]{
                let mut selected=[checked;3];
                let mut budget=(0,0.0,0.0);
                let mut bounds=Rect::NOTHING;
                let output=ctx.run(egui::RawInput{screen_rect:Some(screen),..Default::default()},|ctx|{
                    begin_component_geometry();
                    egui::CentralPanel::default().show(ctx,|ui|{
                        ui.scope(|form|{
                            form.apply_shared_width(CardWidthPolicy::Fixed,width);
                            form.style_mut().wrap_mode=Some(egui::TextWrapMode::Extend);
                            bounds=form.available_rect_before_wrap();
                            budget=checkbox::compact_choice_layout(form.ctx(),form.style(),form.available_width(),&labels);
                            checkbox::compact_choice_group(form,"geometry-choices",&mut selected,&labels,enabled);
                            assert_eq!(form.style().wrap_mode,Some(egui::TextWrapMode::Extend));
                        });
                    });
                });
                assert_eq!(budget.0,1,"multi-line captions require a single column");
                assert!(budget.1<=width&&budget.2>80.0);
                let samples=finish_component_geometry(screen);
                let hits=samples.iter().filter(|s|s.role=="checkbox").map(|s|s.rect).collect::<Vec<_>>();
                assert_eq!(hits.len(),3);
                for (hit,label) in hits.iter().zip(labels){
                    assert!(bounds.expand(0.5).contains_rect(*hit),"choice escaped available width: {hit:?}");
                    let ink=painted_text_rects(&output,label);
                    assert!(ink.iter().any(|(ink,clip)|hit.expand(0.5).contains_rect(*ink)
                        &&clip.expand(0.5).contains_rect(*ink)),"full caption must be visible: {label}");
                }
                assert!(hits[2].height()>24.0);
                for pair in hits.windows(2){
                    assert_geometry_value("wrapped checkbox","gap",pair[1].top()-pair[0].bottom(),4.0,0.5);
                }
                assert_geometry_value("wrapped checkbox","reserved height",hits[2].bottom()-hits[0].top(),budget.2,1.0);
                if let Some(previous)=&baseline{
                    for (old,now) in previous.iter().zip(&hits){assert_rect_geometry("wrapped choice state",*now,*old,0.5);}
                }
                baseline=Some(hits);
                assert_eq!(selected,[checked;3]);
            }
        }
    }

    #[test]
    fn compact_choice_budget_and_native_geometry_track_threshold_and_dpi(){
        use crate::ui_layout::geometry::{CardWidthPolicy,UiWidthPolicyExt as _};
        use crate::ui_test_support::{begin_component_geometry,finish_component_geometry,painted_text_rects};
        let labels=bando_data_access::DISPATCH_FULFILLMENT_METHODS.map(|(_,label)|label);
        let screen=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(900.0,1000.0));
        for scale in [1.0,1.25,1.5,2.0]{
            let ctx=test_context();
            let mut selected=[false;5];
            let mut threshold=0.0;
            let mut previous_ids=None;
            // Prime font layout on the same DPI and use the actual width
            // threshold, not a guessed fixed breakpoint.
            let mut raw=egui::RawInput{screen_rect:Some(screen),..Default::default()};
            raw.viewports.get_mut(&raw.viewport_id).unwrap().native_pixels_per_point=Some(scale);
            let _=ctx.run(raw,|ctx|{
                let (column,single_line)=checkbox::compact_choice_column_metrics(ctx,&ctx.style(),&labels);
                assert!(single_line);
                threshold=2.0*column+8.0;
                assert_eq!(checkbox::compact_choice_layout(ctx,&ctx.style(),threshold-0.5,&labels).0,1);
                assert_eq!(checkbox::compact_choice_layout(ctx,&ctx.style(),threshold,&labels).0,2);
            });
            for (width,columns,enabled) in [(threshold+2.0,2,true),(threshold-2.0,1,true),
                (threshold-2.0,1,false),(threshold+2.0,2,true)]{
                let mut expected=(0,0.0,0.0);
                let mut before=Rect::NOTHING;
                let mut next=Rect::NOTHING;
                let mut raw=egui::RawInput{screen_rect:Some(screen),..Default::default()};
                raw.viewports.get_mut(&raw.viewport_id).unwrap().native_pixels_per_point=Some(scale);
                let output=ctx.run(raw,|ctx|{
                    begin_component_geometry();
                    egui::CentralPanel::default().show(ctx,|ui|{
                        ui.scope(|form|{
                            form.apply_shared_width(CardWidthPolicy::Fixed,width);
                            before=form.available_rect_before_wrap();
                            expected=checkbox::compact_choice_layout(form.ctx(),form.style(),form.available_width(),&labels);
                            checkbox::compact_choice_group(form,"threshold-choices",&mut selected,&labels,enabled);
                            next=form.allocate_exact_size(Vec2::new(20.0,20.0),Sense::hover()).0;
                        });
                    });
                });
                let samples=finish_component_geometry(screen);
                let hits=samples.iter().filter(|s|s.role=="checkbox").collect::<Vec<_>>();
                assert_eq!(hits.len(),labels.len());
                assert_eq!(expected.0,columns,"scale {scale}, width {width}");
                let ordered=labels.map(|label|{
                    let ink=painted_text_rects(&output,label);
                    *hits.iter().find(|sample|ink.iter().any(|(rect,clip)|
                        sample.rect.expand(0.5).contains_rect(*rect)&&clip.expand(0.5).contains_rect(*rect)))
                        .expect("native caption is not clipped")
                });
                let ids=ordered.map(|sample|sample.control_id().expect("native ID"));
                if let Some(previous)=previous_ids{assert_eq!(ids,previous);}
                previous_ids=Some(ids);
                let bottom=ordered.iter().map(|sample|sample.rect.bottom()).fold(f32::NEG_INFINITY,f32::max);
                assert_geometry_value("threshold choices","native height",bottom-ordered[0].rect.top(),expected.2,1.0);
                assert!(next.top()>=bottom-0.5,"following control overlaps choices");
                for sample in ordered{
                    assert!(before.expand(0.5).contains_rect(sample.rect));
                    assert!(sample.clip.expand(0.5).contains_rect(sample.rect));
                }
                assert_eq!(selected,[false;5]);
            }
        }
    }

    #[test]
    fn compact_choice_native_ids_and_focus_survive_column_changes(){
        use crate::ui_layout::geometry::{CardWidthPolicy,UiWidthPolicyExt as _};
        use crate::ui_test_support::{begin_component_geometry,finish_component_geometry,painted_text_rects};
        let ctx=test_context();
        let screen=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(900.0,600.0));
        let labels=["택배","직접 배송","방문 수령"];
        let mut selected=[false;3];
        let draw=|width:f32,selected:&mut [bool;3],events:Vec<egui::Event>|{
            let mut columns=0;
            let output=ctx.run(egui::RawInput{screen_rect:Some(screen),events,..Default::default()},|ctx|{
                begin_component_geometry();
                egui::CentralPanel::default().show(ctx,|ui|{
                    ui.scope(|form|{
                        form.apply_shared_width(CardWidthPolicy::Fixed,width);
                        columns=checkbox::compact_choice_layout(form.ctx(),form.style(),form.available_width(),&labels).0;
                        checkbox::compact_choice_group(form,"focus-choices",selected,&labels,true);
                    });
                });
            });
            let samples=finish_component_geometry(screen);
            let ids=labels.map(|label|{
                let ink=painted_text_rects(&output,label);
                samples.iter().find(|sample|sample.role=="checkbox"&&ink.iter().any(|(rect,_)|
                    sample.rect.expand(0.5).contains_rect(*rect))).and_then(|sample|sample.control_id())
                    .expect("native checkbox response ID")
            });
            assert_ne!(ids[0],ids[1]);assert_ne!(ids[1],ids[2]);assert_ne!(ids[0],ids[2]);
            (columns,ids)
        };
        let (columns,ids)=draw(380.0,&mut selected,vec![]);
        assert_eq!(columns,2);
        ctx.memory_mut(|memory|memory.request_focus(ids[1]));
        assert_eq!(draw(96.0,&mut selected,vec![]),(1,ids));
        assert!(ctx.memory(|memory|memory.has_focus(ids[1])));
        let space=|pressed|egui::Event::Key{key:egui::Key::Space,physical_key:None,pressed,
            repeat:false,modifiers:egui::Modifiers::NONE};
        assert_eq!(draw(96.0,&mut selected,vec![space(true)]),(1,ids));
        assert_eq!(selected,[false,true,false]);
        assert_eq!(draw(380.0,&mut selected,vec![space(false)]),(2,ids));
        assert!(ctx.memory(|memory|memory.has_focus(ids[1])));
        assert_eq!(selected,[false,true,false]);
    }

    #[test]
    fn checkbox_list_native_identity_follows_domain_key_not_row_order(){
        let ctx=test_context();
        let screen=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(500.0,400.0));
        let mut selected=[false;3];
        let draw=|order:&[usize],selected:&mut [bool;3],events:Vec<egui::Event>|{
            let mut ids=[None;3];
            let _=ctx.run(egui::RawInput{screen_rect:Some(screen),events,..Default::default()},|ctx|{
                egui::CentralPanel::default().show(ctx,|ui|{
                    for &key in order{
                        let response=checkbox::checkbox_list_row(ui,("recipient",key),
                            &mut selected[key],"합성 수취인",true,36.0);
                        ids[key]=Some(response.id);
                    }
                });
            });
            ids
        };
        let ids=draw(&[0,1,2],&mut selected,vec![]);
        assert_ne!(ids[0],ids[1]);assert_ne!(ids[1],ids[2]);assert_ne!(ids[0],ids[2]);
        let focus=ids[1].unwrap();
        ctx.memory_mut(|memory|memory.request_focus(focus));
        let shifted=draw(&[2,1],&mut selected,vec![]);
        assert_eq!(shifted,[None,ids[1],ids[2]]);
        assert!(ctx.memory(|memory|memory.has_focus(focus)));
        let key=egui::Event::Key{key:egui::Key::Space,physical_key:None,pressed:true,
            repeat:false,modifiers:egui::Modifiers::NONE};
        assert_eq!(draw(&[1,2],&mut selected,vec![key]),shifted);
        assert_eq!(selected,[false,true,false]);
    }

    #[test]
    fn checked_table_checkbox_paints_neutral_fill_without_leaking_style(){
        fn has_fill(shape:&egui::Shape,hit:Rect,fill:egui::Color32)->bool{
            match shape{
                egui::Shape::Rect(r)=>r.fill==fill&&hit.contains(r.rect.center()),
                egui::Shape::Vec(shapes)=>shapes.iter().any(|s|has_fill(s,hit,fill)),
                _=>false,
            }
        }
        let ctx=test_context();
        let mut baseline=None;
        for (width,height) in [(44.0,34.0),(48.0,42.0)]{
            for checked in [false,true,false]{
                let mut value=checked;
                let mut hit=Rect::NOTHING;
                let output=ctx.run(egui::RawInput{
                    screen_rect:Some(Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(800.0,500.0))),
                    ..Default::default()
                },|ctx|{
                    egui::CentralPanel::default().show(ctx,|ui|{
                        let before=ui.visuals().widgets.inactive.bg_fill;
                        let cell=ui.allocate_exact_size(Vec2::new(width,height),Sense::hover()).0;
                        hit=checkbox::management_table_checkbox(ui,cell,cell,&mut value,true,"contrast-check").rect;
                        assert_eq!(ui.visuals().widgets.inactive.bg_fill,before);
                    });
                });
                if checked{
                    assert!(output.shapes.iter().any(|s|has_fill(&s.shape,hit,theme::checkbox_palette(true,theme::VisualState::Normal).expect("checked palette").fill)));
                }
                assert!(!output.shapes.iter().any(|s|
                    has_fill(&s.shape,hit,theme::selected_palette().fill)||
                    has_fill(&s.shape,hit,theme::selected_palette().border)||
                    has_fill(&s.shape,hit,egui::Color32::from_rgb(140,76,16))));
                assert_eq!(value,checked);
                if let Some((old_width,old_height,old_hit))=baseline{
                    if old_width==width&&old_height==height{
                        assert_rect_geometry("checked checkbox",hit,old_hit,0.5);
                    }
                }
                baseline=Some((width,height,hit));
            }
        }
    }

    #[test]
    fn rendered_table_checkbox_stays_in_header_and_body_cells(){
        let ctx=test_context();
        for (width,height) in [(44.0,34.0),(48.0,42.0)]{
            let mut previous=None;
            for (checked,enabled) in [(false,true),(true,true),(true,false)]{
                let mut value=checked;
                let mut actual=None;
                let _=ctx.run(egui::RawInput::default(),|ctx|{
                    egui::CentralPanel::default().show(ctx,|ui|{
                        let cell=ui.allocate_exact_size(Vec2::new(width,height),Sense::hover()).0;
                        let response=checkbox::management_table_checkbox(ui,cell,cell,
                            &mut value,enabled,"checkbox-cell");
                        assert_eq!(response.enabled(),enabled);
                        actual=Some((cell,response.rect));
                    });
                });
                let (cell,hit)=actual.expect("table checkbox geometry");
                assert_rect_inside("table checkbox",hit,cell,1.0);
                assert_geometry_value("table checkbox","vertical center",hit.center().y,cell.center().y,1.0);
                if let Some(old)=previous{assert_rect_geometry("table checkbox state",hit,old,0.5);}
                else{previous=Some(hit);}
                assert_eq!(value,checked);
            }
        }
    }
}
