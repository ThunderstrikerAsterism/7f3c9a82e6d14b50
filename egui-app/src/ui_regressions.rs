#![cfg(test)]
//! Cross-module UI regression contracts.

use eframe::egui::{self,Align,Layout,Rect,Sense,Ui,Vec2};

use crate::{theme,typography};
use crate::ui_primitives::*;
use crate::status_notice::{management_body_state_overlay,body_error_overlay};

use crate::composite_reception::{reception_item_row,reception_freight_row_controls};

use crate::ui_layout::{fixed_row,fixed_result_viewport,management_top_content,reception_goods_viewport,reception_docked_goods_scroll};


use crate::ui_test_support::{test_context,production_source_for_contract,assert_layout_rects_invariant};
use crate::checkbox::*;
use crate::card::*;
// Composite widgets import primitive renderers from their owning modules.
use crate::button::reception_item_header_action;






use crate::dropdown::{management_dropdown,management_status_dropdown,management_dropdown_compact,management_dropdown_option,management_status_dropdown_option,management_dropdown_compact_option};


// Shared table primitives used by reception and other composite widgets.
use crate::table::{reception_items_header};

#[cfg(test)]
mod result_viewport_invariance_tests{
    use super::*;
    #[test]
    fn empty_pending_and_populated_lists_keep_following_controls_fixed(){
        for width in [480.0,800.0,1200.0]{
            let mut baseline:Option<[(&str,Rect);2]>=None;
            for count in [0,1,30]{
                let ctx=test_context();
                let _=ctx.run(egui::RawInput{
                    screen_rect:Some(Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(width,800.0))),
                    ..Default::default()
                },|ctx|{
                    egui::CentralPanel::default().show(ctx,|ui|{
                        let (slot,())=fixed_result_viewport(ui,"results",180.0,|list|{
                            for _ in 0..count{list.label("상품 검색 결과");}
                        });
                        let next=crate::button::action(ui,"다음 조작부",theme::ButtonRole::Standard,true);
                        let current=[("results",slot),("next",next.rect)];
                        if let Some(previous)=baseline.as_ref(){
                            assert_layout_rects_invariant(previous,&current);
                        }else{baseline=Some(current);}
                    });
                });
            }
        }
    }
}

#[cfg(test)]
mod fixed_layout_slot_contract_tests {
    use super::*;

    #[test]
    fn optional_status_keeps_its_rect_and_the_next_control_fixed(){
        let mut measured=Vec::new();
        for message in [
            None,
            Some("상태 안내문이 표시됩니다."),
            Some("수량 확인 필요: 123건 / 저장 중인 변경사항과 검증 오류가 있어 적용할 수 없습니다."),
            Some("SQLite: database is locked"),
        ]{
            let ctx=test_context();
            let _=ctx.run(egui::RawInput::default(),|ctx|{
                egui::CentralPanel::default().show(ctx,|ui|{
                    ui.set_width(520.0);
                    let expected_gap=ui.spacing().item_spacing.y;
                    let slot=crate::ui_layout::management_status_line(ui,message,message,true);
                    let (next,_)=ui.allocate_exact_size(
                        Vec2::new(120.0,theme::ACTION_STANDARD_HEIGHT),Sense::hover()
                    );
                    measured.push((slot,next,next.top()-slot.bottom(),expected_gap));
                });
            });
        }
        for current in measured.iter().skip(1){
            assert_eq!(measured[0].0,current.0,
                "status text must not alter the allocated status Rect");
            assert_eq!(measured[0].1,current.1,
                "status text must not move the following control");
            assert!((current.2-current.3).abs()<0.5,
                "status row must consume exactly one allocation");
        }
        assert!((measured[0].0.height()-typography::METADATA_LINE_HEIGHT).abs()<0.5);
        assert!((measured[0].2-measured[0].3).abs()<0.5,
            "the fixed status row must consume exactly one parent allocation");
    }

    #[test]
    fn body_errors_preserve_reserved_viewport_and_following_control_geometry(){
        for width in [300.0,520.0,800.0]{
            let ctx=test_context();
            let mut baseline:Option<[(&str,Rect);2]>=None;
            for message in [
                None,
                Some("배송 운임을 확인하세요."),
                Some("SQLite: database is locked"),
                Some("배송 운임을 확인하세요.\nSQLite: no such table: core_orders\n상품 수량을 확인하세요."),
                None,
            ]{
                let _=ctx.run(egui::RawInput{
                    screen_rect:Some(Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(width,480.0))),
                    ..Default::default()
                },|ctx|{
                    egui::CentralPanel::default().show(ctx,|ui|{
                        let size=Vec2::new(ui.available_width(),typography::METADATA_LINE_HEIGHT);
                        let (body,_)=ui.allocate_exact_size(size,Sense::hover());
                        let cursor=ui.cursor();
                        let min_rect=ui.min_rect();
                        if let Some(error)=message{
                            body_error_overlay(ui,body,"reception.review",error);
                        }
                        assert_eq!(ui.cursor(),cursor,"error overlay must not advance the parent cursor");
                        assert_eq!(ui.min_rect(),min_rect,"error overlay must not enlarge the parent");
                        let (next,_)=ui.allocate_exact_size(
                            Vec2::new(120.0,theme::ACTION_STANDARD_HEIGHT),Sense::hover()
                        );
                        let current=[("reserved body",body),("following control",next)];
                        if let Some(previous)=baseline.as_ref(){
                            assert_layout_rects_invariant(previous,&current);
                        }else{
                            baseline=Some(current);
                        }
                    });
                });
            }
            assert!(baseline.is_some());
        }
    }

    #[test]
    fn optional_action_keeps_its_row_and_the_next_control_fixed(){
        let mut measured=Vec::new();
        for visible in [false,true]{
            let ctx=test_context();
            let _=ctx.run(egui::RawInput::default(),|ctx|{
                egui::CentralPanel::default().show(ctx,|ui|{
                    ui.set_width(520.0);
                    let row_width=ui.available_width();
                    let expected_gap=ui.spacing().item_spacing.y;
                    let (row,_)=fixed_row(
                        ui,Vec2::new(row_width,theme::ACTION_STANDARD_HEIGHT),
                        Layout::left_to_right(Align::Center),|contents|{
                            if visible{crate::button::action(
                                contents,"설정",theme::ButtonRole::Standard,true
                            );}
                        }
                    );
                    let (next,_)=ui.allocate_exact_size(
                        Vec2::new(120.0,theme::ACTION_STANDARD_HEIGHT),Sense::hover()
                    );
                    measured.push((row,next,next.top()-row.bottom(),expected_gap));
                });
            });
        }
        assert_eq!(measured[0].0,measured[1].0);
        assert_eq!(measured[0].1,measured[1].1);
        assert!((measured[0].0.height()-theme::ACTION_STANDARD_HEIGHT).abs()<0.5);
        assert!((measured[0].2-measured[0].3).abs()<0.5,
            "the fixed action row must consume exactly one parent allocation");
    }
}

#[cfg(test)]
mod management_async_layout_contract_tests {
    use super::*;

    #[test]
    fn loading_and_empty_overlays_do_not_advance_parent_cursor(){
        let ctx=egui::Context::default();
        let mut checked=false;
        let _=ctx.run(egui::RawInput::default(),|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                ui.set_width(480.0);
                let body=ui.available_rect_before_wrap();
                let cursor=ui.cursor();
                for caption in [
                    None,Some("자료 조회 중"),Some("검색 결과가 없습니다."),
                    Some("완료"),None
                ]{
                    management_body_state_overlay(
                        ui,Rect::from_min_size(body.min,Vec2::new(300.0,100.0)),
                        caption
                    );
                    assert_eq!(ui.cursor(),cursor,
                        "asynchronous state must not allocate a layout row");
                }
                checked=true;
            });
        });
        assert!(checked);
    }

    #[test]
    fn fixed_list_states_use_shared_overlay(){
        for source in [include_str!("order_history_manager.rs"),include_str!("excel_manager.rs"),
            include_str!("client_manager.rs"),include_str!("client_chooser.rs"),
            include_str!("product_manager.rs"),include_str!("model_group_manager.rs")]{
            assert!(source.contains("crate::status_notice::management_body_state_overlay("));
        }
        let history=include_str!("order_history_manager.rs");
        assert!(!history.contains("let galley=typography::management_control_text_galley("));
    }

    #[test]
    fn pending_and_loaded_kpis_consume_identical_height(){
        let mut measured=Vec::new();
        for count in [None,Some(27)]{
            let ctx=egui::Context::default();
            // The production app installs its named emphasis font family
            // before drawing KPI cards. The geometry test must do the same.
            crate::typography::install(&ctx);
            let mut consumed=None;
            let _=ctx.run(egui::RawInput::default(),|ctx|{
                egui::CentralPanel::default().show(ctx,|ui|{
                    ui.set_width(600.0);
                    let start=ui.cursor().top();
                    if let Some(count)=count{
                        management_summary_card(ui,"등록 상품",count);
                    }else{
                        management_summary_card_value(ui,"등록 상품","—");
                    }
                    consumed=Some(ui.cursor().top()-start);
                });
            });
            measured.push(consumed.expect("KPI was laid out"));
        }
        assert_eq!(measured[0],measured[1],
            "placeholder KPI must use exact production card geometry");
    }

    #[test]
    fn pending_and_loaded_kpi_rows_keep_geometry_at_reference_and_narrow_sizes(){
        fn measure(screen:Vec2,pending:bool)->f32{
            let ctx=egui::Context::default();
            crate::typography::install(&ctx);
            let mut consumed=None;
            let mut raw=egui::RawInput::default();
            raw.screen_rect=Some(Rect::from_min_size(egui::Pos2::ZERO,screen));
            let _=ctx.run(raw,|ctx|{
                egui::CentralPanel::default().show(ctx,|ui|{
                    ui.set_width((screen.x-32.0).max(1.0));
                    let start=ui.cursor().top();
                    ui.horizontal_wrapped(|strip|{
                        strip.spacing_mut().item_spacing=Vec2::new(
                            theme::SPACE_8,theme::SPACE_8
                        );
                        for label in ["등록 상품","모델군","별칭","브랜드"]{
                            if pending{
                                management_summary_card_value(strip,label,"—");
                            }else{
                                management_summary_card(strip,label,27);
                            }
                        }
                    });
                    consumed=Some(ui.cursor().top()-start);
                });
            });
            consumed.expect("KPI row was laid out")
        }
        for screen in [
            Vec2::new(1920.0,1080.0),
            Vec2::new(1366.0,768.0),
            Vec2::new(900.0,650.0)
        ]{
            let pending=measure(screen,true);
            let loaded=measure(screen,false);
            assert!((pending-loaded).abs()<=0.5,
                "KPI row height changed at {screen:?}: pending={pending}, loaded={loaded}");
        }
    }

    #[test]
    fn pending_card_helper_matches_shared_master_shell_at_reference_and_narrow_sizes(){
        fn measure(screen:Vec2,use_pending_helper:bool)->(f32,f32,f32,Rect,f32){
            let ctx=egui::Context::default();
            crate::typography::install(&ctx);
            let mut measured=None;
            let mut raw=egui::RawInput::default();
            raw.screen_rect=Some(Rect::from_min_size(egui::Pos2::ZERO,screen));
            let _=ctx.run(raw,|ctx|{
                egui::CentralPanel::default().show(ctx,|ui|{
                    ui.set_width((screen.x-32.0).max(1.0));
                    let page_origin_y=ui.cursor().top();
                    let (_,title,_)=crate::ui_layout::management_page_header(ui,"상품 관리",&[
                        ("상품 목록",true,true),("카테고리 관리",false,true),("모델군 관리",false,true),
                        ("별칭 관리",false,true),("브랜드 관리",false,true)
                    ],|_|{});
                    let title_bottom=title.bottom();
                    let tabs_bottom=ui.cursor().top();
                    management_top_content(ui,|top|{
                        top.horizontal_wrapped(|strip|{
                            strip.spacing_mut().item_spacing=Vec2::new(
                                theme::SPACE_8,theme::SPACE_8
                            );
                            for label in ["등록 상품","모델군","별칭","브랜드"]{
                                if use_pending_helper{
                                    management_summary_card_value(strip,label,"—");
                                }else{
                                    management_summary_card(strip,label,27);
                                }
                            }
                        });
                    });
                    let kpi_bottom=ui.cursor().top();
                    ui.add_space(theme::SPACE_12);
                    align_management_primary_card(ui,page_origin_y);
                    let card=if use_pending_helper{
                        management_pending_primary_card(ui)
                    }else{
                        let min_height=management_master_table_card_min_inner_height(ui);
                        crate::card::management_master_table_frame().show(ui,|panel|{
                            fill_management_primary_card(panel,min_height);
                        }).response.rect
                    };
                    measured=Some((
                        title_bottom,tabs_bottom,kpi_bottom,card,ui.cursor().top()
                    ));
                });
            });
            measured.expect("primary card was laid out")
        }
        let near=|a:f32,b:f32|(a-b).abs()<=0.5;
        for screen in [
            Vec2::new(1920.0,1080.0),
            Vec2::new(1366.0,768.0),
            Vec2::new(900.0,650.0)
        ]{
            let helper=measure(screen,true);
            let direct=measure(screen,false);
            assert!(near(helper.0,direct.0),"title slot moved at {screen:?}");
            assert!(near(helper.1,direct.1),"tab slot moved at {screen:?}");
            assert!(near(helper.2,direct.2),"KPI slot moved at {screen:?}");
            for (helper_edge,direct_edge) in [
                (helper.3.left(),direct.3.left()),
                (helper.3.top(),direct.3.top()),
                (helper.3.right(),direct.3.right()),
                (helper.3.bottom(),direct.3.bottom()),
                (helper.4,direct.4)
            ]{
                assert!(near(helper_edge,direct_edge),
                    "pending helper Rect differs from shared master shell at {screen:?}: helper={:?}, direct={:?}",
                    helper.3,direct.3);
            }
        }
    }

    #[test]
    fn management_async_renderers_keep_table_slots_invariant(){
        let products=include_str!("product_manager.rs");
        // Source-level assertions inspect the production renderer ONLY:
        // separate test strings may intentionally mention prohibited patterns.
        let rendered=products.split("pub fn show_page(").nth(1).unwrap()
            .split("    fn product_price_candidate(").next().unwrap();
        assert!(rendered.contains("crate::status_notice::management_body_state_overlay("));
        assert!(!rendered.contains("let empty_reserve=if self.products.is_empty()"));
        assert!(!rendered.contains("management_list_strip_frame().show(panel,|empty|"));
        let settlement=include_str!("daily_settlement_manager.rs");
        assert!(settlement.contains("let values=["));
        assert!(settlement.contains("for (index,(name,value)) in ["));
        let model_groups=include_str!("model_group_manager.rs");
        assert!(!model_groups.contains("if self.dirty(){\n                                crate::ui_primitives::soft_divider(right);"));
        let aliases=include_str!("alias_manager.rs");
        assert!(aliases.contains("fn alias_diagnostic("));
        assert!(aliases.contains("let diagnostic=alias_diagnostic(item,&warnings);"));
        assert!(aliases.contains("crate::table::registry_table("));
        assert!(!aliases.contains("hit.on_hover_text(detail);"));
        let settings=include_str!("settings_view.rs");
        assert!(settings.contains("if conflict{"));
        assert!(settings.contains("heading.with_layout(Layout::right_to_left(Align::Center)"));
        assert!(!settings.contains("if conflict && crate::ui_layout::management_top_content"));
    }
}

#[cfg(test)]
mod management_async_behavior_regression_tests {
    #[test]
    fn pending_states_preserve_actions_and_error_channels(){
        let freight=include_str!("freight_manager.rs");
        assert!(freight.contains("crate::card::management_pending_primary_card(ui);"));
        assert!(freight.contains("floating_notice::sync("));
        assert!(freight.contains("gateway.mutate_shipping("));

        let products=include_str!("product_manager.rs");
        assert!(products.contains("crate::status_notice::management_body_state_overlay("));
        assert!(products.contains("self.start_write(\"set_price\""));
        assert!(products.contains("self.start_write(\"upsert_brand\""));
        assert!(products.contains("self.start_write(\"save_alias\""));
        assert!(products.contains("crate::card::management_pending_primary_card(ui);"));

        let settings=include_str!("settings_view.rs");
        assert!(settings.contains("if !self.loaded || self.source.is_null(){"));
        assert!(settings.contains("crate::card::management_pending_primary_card(ui);"));
        let page=settings.split("pub fn show_page(").nth(1).unwrap()
            .split("fn show_basic(").next().unwrap();
        let basic=settings.split("fn show_basic(").nth(1).unwrap()
            .split("fn show_basic_body(").next().unwrap();
        assert!(page.contains("crate::ui_layout::management_scroll_page(ui,(\"settings-view\",self.tab.label()),"));
        assert!(page.contains("SettingsTab::System=>{self.show_system(scroll);false}"));
        assert!(basic.contains("crate::ui_layout::management_scroll_page(ui,\"settings-basic-body\","));
        let save_enabled=settings.split_once("fn save_enabled(&self)->bool{").unwrap().1
            .split('}').next().unwrap();
        for guard in ["!self.read_only()","!self.busy()","self.dirty()",
            "settings_required_complete(settings(&self.source),&self.draft)"]{
            assert!(save_enabled.contains(guard),"settings save not guarded by {guard}");
        }
        for body in [page,basic]{
            assert!(body.contains("if clicked{self.save(gateway,ui.ctx().clone());}"));
        }
        let layout=include_str!("settings_layout.rs");
        assert!(include_str!("ui_layout.rs").contains(".max_height(height).auto_shrink([false,false]).show(ui,body).inner"));
        assert!(layout.contains("Layout::right_to_left(Align::Center),|actions|"));
        assert!(layout.contains("crate::button::action(actions,\"설정 저장\",theme::ButtonRole::Primary,enabled)"));
        assert!(!include_str!("ui_layout.rs").contains("fn management_save_page("));

        let messages=include_str!("automatic_message_manager.rs");
        assert!(messages.contains("if !self.loaded{"));
        assert!(messages.contains("crate::card::measured_management_section_card(ui,|card|{"));
        assert!(messages.contains("crate::button::management_subtabs(body,"));
        assert!(!messages.contains("align_management_primary_card("));
        assert!(messages.contains("self.start_save("));
        assert!(messages.contains("pub fn show_confirmation("));

        let excel=include_str!("product_excel_ui.rs");
        let menu=excel.split("pub fn show_menu(").nth(1).unwrap()
            .split("pub fn show_review(").next().unwrap();
        assert!(menu.contains("let enabled=!self.busy()&&allowed;"));
        // Product and client workbooks share the same asynchronous menu.
        // Verify the actual dispatch and selected workbook kind, not the
        // retired single-argument product-only signature.
        assert_eq!(menu.matches("let client=self.client;").count(),2);
        assert!(menu.contains("menu.workbook_action("));
        assert!(menu.contains("self.start(ctx,move||export_file(native.as_ref(),client));"));
        assert!(menu.contains("self.start(ctx,move||preview_file(native.as_ref(),client));"));
    }

    #[test]
    fn async_placeholders_keep_slots_and_manual_edit_evidence(){
        let settlement=include_str!("daily_settlement_manager.rs");
        let values=settlement.split("let values=[").nth(1).unwrap()
            .split("];").next().unwrap();
        assert_eq!(values.matches("unwrap_or_else(||\"—\"").count(),4);
        assert!(settlement.contains(".auto_shrink([false,false])"));
        assert!(!settlement.contains("변경한 결산 날짜를 조회하고 있습니다."));
        assert!(!settlement.contains("결산 자료 확인 중"));
        assert!(settlement.contains("align_management_primary_card(ui,page_origin_y)"));
        assert!(settlement.contains("report_body_height(indices.len()"));
        assert!(settlement.contains("range_date_picker_with_notice("));
        assert!(!settlement.contains("fixed_result_viewport(review"));
        assert!(settlement.contains("if !valid_date(date_input){"));

        let model_groups=include_str!("model_group_manager.rs");
        assert!(model_groups.contains("writable&&!busy&&!nested&&self.dirty()"));
        assert!(model_groups.contains("workspace.header(title,\"닫기\""));

        let aliases=include_str!("alias_manager.rs");
        assert!(aliases.contains("fn alias_diagnostic("));
        assert!(aliases.contains("let diagnostic=alias_diagnostic(item,&warnings);"));
        assert!(aliases.contains("crate::table::registry_table("));
        assert!(aliases.contains("Role::Status,false,(id,3)"));

        let main=include_str!("main.rs");
        assert!(main.contains("crate::composite_client::reception_client_summary_card_editable("));
        assert!(main.contains("let client_card_height = if has_source"));
        assert!(main.contains("fn apply_manual_event("));
        assert!(main.contains("row.edit_history.push("));
        assert!(main.contains("row.manual_model=Some("));
    }
}

#[cfg(test)]
mod shared_screen_component_contract_tests {
    use crate::ui_test_support::production_source_for_contract as production_source;

    #[test]
    fn inline_geometry_probe_does_not_truncate_production_source(){
        let source="fn screen(){\n    #[cfg(test)]\n    record_geometry();\n    crate::input::multiline_text_field();\n}\n#[cfg(test)]\nmod tests {\n    fn test_only(){}\n}";
        let production=production_source(source);
        assert!(production.contains("crate::input::multiline_text_field("));
        assert!(!production.contains("fn test_only("));
    }

    #[test]
    fn production_after_multiple_test_modules_remains_visible(){
        let source="fn before(){}\n#[cfg(test)]\nmod first {\n    fn test_one(){}\n}\nfn between(){}\n#[cfg(test)]\nmod second {\n    fn test_two(){}\n}\nfn after(){}\n";
        let production=production_source(source);
        for name in ["fn before(","fn between(","fn after("]{assert!(production.contains(name));}
        assert!(!production.contains("fn test_one("));
        assert!(!production.contains("fn test_two("));
    }

    #[test]
    fn standard_screens_do_not_rebuild_shared_controls(){
        let standard_controls=[
            "Button::new(",
            "Frame::new(",
            "TextEdit::singleline(",
            "TextEdit::multiline(",
            "Checkbox::new(",
            "ComboBox::",
            ".checkbox("
        ];
        let cases=[
            ("floating_notice.rs",include_str!("floating_notice.rs")),
            ("reception_service.rs",include_str!("reception_service.rs")),
            ("review_panel.rs",include_str!("review_panel.rs")),
            ("gateway.rs",include_str!("gateway.rs")),
            ("http_gateway.rs",include_str!("http_gateway.rs")),
            ("preview_store.rs",include_str!("preview_store.rs")),
            ("source_autosave.rs",include_str!("source_autosave.rs")),
            ("clipboard_intake.rs",include_str!("clipboard_intake.rs")),
            ("ocr_learning.rs",include_str!("ocr_learning.rs")),
            ("client_directory.rs",include_str!("client_directory.rs")),
            ("client_master.rs",include_str!("client_master.rs")),
            ("client_manager.rs",include_str!("client_manager.rs")),
            ("client_search_tags.rs",include_str!("client_search_tags.rs")),
            ("automatic_message_manager.rs",include_str!("automatic_message_manager.rs")),
            ("category_manager.rs",include_str!("category_manager.rs")),
            ("category_dropdown.rs",include_str!("category_dropdown.rs")),
            ("alias_manager.rs",include_str!("alias_manager.rs")),
            ("latest_job.rs",include_str!("latest_job.rs")),
            ("brand_manager.rs",include_str!("brand_manager.rs")),
            ("model_group_manager.rs",include_str!("model_group_manager.rs")),
            ("product_manager.rs",include_str!("product_manager.rs")),
            ("product_excel.rs",include_str!("product_excel.rs")),
            ("product_excel_ui.rs",include_str!("product_excel_ui.rs")),
            ("client_chooser.rs",include_str!("client_chooser.rs")),
            ("business_state.rs",include_str!("business_state.rs")),
            ("native_order_change.rs",include_str!("native_order_change.rs")),
            ("pricing_basis.rs",include_str!("pricing_basis.rs")),
            ("reception_jobs.rs",include_str!("reception_jobs.rs")),
            ("source_highlight.rs",include_str!("source_highlight.rs")),
            ("workflow_board.rs",include_str!("workflow_board.rs")),
            ("manual_workspace.rs",include_str!("manual_workspace.rs")),
            ("catalog_query_bridge.rs",include_str!("catalog_query_bridge.rs")),
            ("item_editor.rs",include_str!("item_editor.rs")),
            ("product_images.rs",include_str!("product_images.rs")),
            ("manual_source_view.rs",include_str!("manual_source_view.rs")),
            ("kakao_context.rs",include_str!("kakao_context.rs")),
            ("kakao_dock.rs",include_str!("kakao_dock.rs")),
            ("settings_store.rs",include_str!("settings_store.rs")),
            ("settings_view.rs",include_str!("settings_view.rs")),
            ("freight_manager.rs",include_str!("freight_manager.rs")),
            ("order_history_manager.rs",include_str!("order_history_manager.rs")),
            ("order_history_detail.rs",include_str!("order_history_detail.rs")),
            ("order_history_memo.rs",include_str!("order_history_memo.rs")),
            ("daily_settlement_manager.rs",include_str!("daily_settlement_manager.rs")),
            ("excel_manager.rs",include_str!("excel_manager.rs")),
            ("excel_service.rs",include_str!("excel_service.rs")),
            ("management_queries.rs",include_str!("management_queries.rs")),
        ];
        for (name,file) in cases {
            let source=production_source(file);
            for token in &standard_controls {
                assert!(!source.contains(*token),
                    "{name} bypasses the shared UI layer with {token}");
            }
        }

        // These two files own intentionally unique frame surfaces, but must
        // still route ordinary controls through the shared component layer.
        let special=[
            ("workflow_board_ui.rs",include_str!("workflow_board_ui.rs")),
            ("settings_help.rs",include_str!("settings_help.rs")),
        ];
        let ordinary_controls=[
            "Button::new(","TextEdit::singleline(","TextEdit::multiline(",
            "Checkbox::new(","ComboBox::",".checkbox("
        ];
        for (name,file) in special {
            let source=production_source(file);
            for token in &ordinary_controls {
                assert!(!source.contains(*token),
                    "{name} bypasses the shared UI layer with {token}");
            }
        }

        // main.rs keeps custom selectable source-document rendering and
        // native window chrome; its standard checkboxes are not exceptions.
        let main=include_str!("main.rs");
        assert!(!main.contains("Checkbox::new("));
        assert!(!main.contains(".checkbox("));
    }

    #[test]
    fn migrated_screens_keep_their_shared_component_entrypoints(){
        let excel=production_source(include_str!("product_excel_ui.rs"));
        assert!(excel.contains("crate::table::management_readonly_table("));
        assert!(excel.contains("crate::checkbox::checkbox("));


    }
}

#[cfg(test)]
mod common_action_tooltip_tests{
    use super::*;
    #[test]
    fn only_overflowing_text_qualifies_for_a_tooltip(){
        let rect=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(100.0,20.0));
        assert!(!text_exceeds_rect(Vec2::new(80.0,18.0),rect));
        assert!(!text_exceeds_rect(Vec2::new(100.0,20.0),rect));
        assert!(text_exceeds_rect(Vec2::new(101.0,18.0),rect));
        assert!(text_exceeds_rect(Vec2::new(80.0,21.0),rect));
    }


    #[test]
    fn positioned_overflow_detects_clipping_and_elision(){
        let visible=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(100.0,20.0));
        let fitting=Rect::from_min_size(egui::pos2(4.0,2.0),Vec2::new(90.0,16.0));
        assert!(!positioned_text_overflow(fitting,visible,false));
        assert!(positioned_text_overflow(fitting,visible,true));
        assert!(positioned_text_overflow(fitting.translate(egui::vec2(10.0,0.0)),visible,false));
    }

    #[test]
    fn truncated_labels_have_exactly_one_tooltip_owner(){
        fn full_text_count(shape:&egui::Shape,full:&str)->usize{
            match shape{
                egui::Shape::Text(text)=>usize::from(!text.galley.elided&&text.galley.text()==full),
                egui::Shape::Vec(shapes)=>shapes.iter().map(|shape|full_text_count(shape,full)).sum(),
                _=>0
            }
        }
        let full="BD 950 microphone stand";
        for explicit in [false,true]{
            for width in [48.0,400.0]{
                let ctx=test_context();
                let mut count=0usize;
                let mut pointer=egui::pos2(20.0,20.0);
                // Real pointer and elapsed hover time exercise the overlay
                // ownership guard, unlike forcing every popup visible.
                for frame in 0..16{
                    let output=ctx.run(egui::RawInput{
                        screen_rect:Some(Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(800.0,500.0))),
                        time:Some(frame as f64*0.1),predicted_dt:0.1,
                        // Send a movement only when the pointer actually changes.
                        // Repeated synthetic movements can reset native hover settling.
                        events:if frame<=1{vec![egui::Event::PointerMoved(pointer)]}else{Vec::new()},
                        focused:true,
                        ..Default::default()
                    },|ctx|{
                        egui::CentralPanel::default().show(ctx,|ui|{
                            let label=if explicit{
                                truncated_label_for_explicit_tooltip(typography::body(full))
                            }else{truncated_label(typography::body(full))};
                            let response=ui.add_sized(Vec2::new(width,32.0),label);
                            pointer=response.rect.center();
                            if explicit{overflow_tooltip(response,width<100.0,full);}
                        });
                    });
                    count=output.shapes.iter().map(|shape|full_text_count(&shape.shape,full)).sum();
                }
                // Narrow: one full tooltip, elided label excluded. Wide:
                // one full label, no tooltip. Neither may draw two copies.
                assert_eq!(count,1,"explicit={explicit}, width={width}");
            }
        }
    }

    #[test]
    fn native_label_elision_uses_actual_width_for_reviewed_text_roles(){
        let ctx=test_context();
        let text="반도스탠드 대형 오케스트라 보면대";
        let roles:[(&str,fn(&str)->egui::RichText);4]=[
            ("modal title",typography::modal_title),
            ("modal description",typography::caption),
            ("form control value",typography::form_control_label),
            ("body / shipment / folder / warning",typography::body),
        ];
        let _=ctx.run(egui::RawInput{
            screen_rect:Some(Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(1024.0,600.0))),
            ..Default::default()
        },|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                for (role,style) in roles{
                    for (width,expected_elided) in [(60.0,true),(800.0,false)]{
                        ui.allocate_ui_with_layout(
                            Vec2::new(width,36.0),Layout::left_to_right(Align::Center),|slot|{
                                slot.set_width(width);
                                let (_,galley,_)=truncated_label_for_explicit_tooltip(style(text))
                                    .layout_in_ui(slot);
                                assert_eq!(galley.elided,expected_elided,
                                    "{role}: wrong native elision at width {width}");
                                assert_eq!(galley.text(),text,
                                    "{role}: native tooltip must retain the original string");
                            }
                        );
                    }
                }
            });
        });
    }
}

#[cfg(test)]
mod reception_state_layout_invariance_tests{
    use super::*;

    fn render(width:f32,pending:bool,editable:bool)->Vec<(&'static str,Rect)>{
        let ctx=test_context();
        let mut rects=Vec::new();
        let _=ctx.run(egui::RawInput{
            screen_rect:Some(Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(width,800.0))),
            ..Default::default()
        },|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                let header=reception_item_header_action(ui,pending,editable);
                rects.push(("header action",header.rect));
                reception_items_header(ui,true);
                let cells=reception_item_row(
                    ui,"BD 709-1",if pending{"—"}else{"1개"},"—",[false;3],editable,true
                );
                rects.extend([("product",cells.product.rect),("quantity",cells.quantity.rect),
                    ("amount",cells.amount.rect)]);
                ui.add_space(theme::SPACE_8);
                let freight=reception_freight_row_controls(
                    ui,"운임",Some(3000),Some(false),editable,true,editable,false,
                    crate::composite_reception::DeliveryOptions{quick:Some((false,editable)),remote:Some((Some(false),editable)),..Default::default()}
                );
                rects.push(("freight amount",freight.amount_rect.expect("freight amount slot")));
                ui.add_space(theme::SPACE_8);
                let origin=ui.cursor().top();
                crate::composite_reception::reception_item_origin_action_editable(ui,Some("FACTORY"),editable,None);
                rects.push(("origin row",Rect::from_min_max(
                    egui::pos2(ui.min_rect().left(),origin),
                    egui::pos2(ui.min_rect().right(),ui.cursor().top())
                )));
                let footer=crate::button::action(ui,"초안에 적용",theme::ButtonRole::Standard,editable);
                rects.push(("following action",footer.rect));
            });
        });
        rects
    }

    #[test]
    fn pending_assignment_and_issue_feedback_do_not_move_reception_controls(){
        for width in [480.0,800.0,1200.0]{
            let base=render(width,false,true);
            for (pending,editable) in [(true,true),(true,false),(false,false)]{
                assert_layout_rects_invariant(&base,&render(width,pending,editable));
            }
        }
    }

    #[test]
    #[should_panic(expected="layout drift")]
    fn invariant_detector_rejects_inserted_row(){
        let a=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(100.0,34.0));
        assert_layout_rects_invariant(&[("freight",a)],
            &[("freight",a.translate(Vec2::new(0.0,24.0)))]);
    }

    #[test]
    fn production_consumers_do_not_reinsert_item_feedback_rows(){
        let manual=include_str!("manual_workspace.rs");
        let production=production_source_for_contract(manual);
        assert!(!production.contains("crate::button::action(items_ui,\"상품 선택 취소\""));
        assert!(production.contains("crate::button::reception_item_header_action("));
        let main=include_str!("main.rs");
        assert!(!main.contains("items_ui.label(typography::status("));
        assert!(!main.contains("components::reception_item_issue_values("));
        assert!(main.contains("self.review_panel.show_with_client_actions("));
    }
}

#[cfg(test)]
mod shared_detail_divider_contract_tests {
    #[test]
    fn order_history_detail_uses_shared_soft_dividers(){
        let source=include_str!("order_history_detail.rs");
        assert_eq!(source.matches("crate::ui_primitives::soft_divider(").count(),1);
        assert_eq!(source.matches("crate::ui_primitives::section_divider(").count(),2);
        assert!(!source.contains(".separator("));
    }
}

#[cfg(test)]
mod shared_selection_interaction_tests {
    use super::*;

    fn raw(ctx:&egui::Context,events:Vec<egui::Event>)->egui::RawInput{
        egui::RawInput{
            screen_rect:Some(Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(900.0,700.0))),
            time:Some(ctx.input(|i|i.time)+0.05),predicted_dt:0.05,
            events,..Default::default()
        }
    }
    fn click<R>(pos:egui::Pos2,mut draw:impl FnMut(Vec<egui::Event>)->R)->R{
        draw(vec![egui::Event::PointerMoved(pos)]);
        for pressed in [true,false]{
            draw(vec![egui::Event::PointerButton{
                pos,button:egui::PointerButton::Primary,pressed,
                modifiers:egui::Modifiers::NONE
            }]);
        }
        draw(vec![])
    }
    // Sample the actual response interior, away from antialiased borders
    // and rounded corners. Outside probes are deliberately far enough from
    // the widget that egui's native pointer-radius tolerance cannot snap.
    fn hit_probes(rect:Rect)->[egui::Pos2;5]{
        let x=rect.width()*0.2;
        let y=rect.height()*0.2;
        [rect.center(),egui::pos2(rect.left()+x,rect.center().y),
            egui::pos2(rect.right()-x,rect.center().y),
            egui::pos2(rect.center().x,rect.top()+y),
            egui::pos2(rect.center().x,rect.bottom()-y)]
    }
    #[test]
    fn actual_action_button_hit_area_edges_disabled_and_neighbor_are_independent(){
        use theme::ButtonRole;
        for role in [ButtonRole::Standard,ButtonRole::Primary,ButtonRole::Danger,
            ButtonRole::Emphasized,ButtonRole::TableSecondary,ButtonRole::Quiet,
            ButtonRole::Navigation,ButtonRole::ActiveNavigation,
            ButtonRole::ManagementTab,ButtonRole::ActiveManagementTab,
            ButtonRole::KakaoControl,ButtonRole::ActiveKakaoControl]{
            for scale in [1.0_f32,1.25,1.5]{
                for probe in 0..7{
                    let ctx=test_context();
                    ctx.set_pixels_per_point(scale);
                    let mut actions=0;
                    let mut neighbors=0;
                    let mut draw=|enabled,parent,events|{
                        let mut frame=None;
                        let _=ctx.run(raw(&ctx,events),|ctx|{
                            egui::CentralPanel::default().show(ctx,|ui|{
                                ui.horizontal(|ui|{
                                    let response=ui.add_enabled_ui(parent,|ui|
                                        crate::button::action_with_min_width(ui,"적용",role,enabled,120.0)).inner;
                                    ui.add_space(16.0);
                                    let neighbor=crate::button::action_with_min_width(ui,"다른 작업",ButtonRole::Standard,true,120.0);
                                    if response.clicked(){actions+=1;}
                                    if neighbor.clicked(){neighbors+=1;}
                                    frame=Some((response.rect,neighbor.rect,response.enabled()));
                                });
                            });
                        });
                        frame.unwrap()
                    };
                    let base=draw(true,true,vec![]);
                    let (pos,enabled,parent)=match probe{
                        0..=4=>(hit_probes(base.0)[probe],true,true),
                        5=>(base.1.center(),true,true),
                        _=>(base.0.center(),false,true)
                    };
                    let current=click(pos,|events|draw(enabled,parent,events));
                    assert_layout_rects_invariant(&[("action",base.0),("neighbor",base.1)],
                        &[("action",current.0),("neighbor",current.1)]);
                    assert_eq!(current.2,enabled&&parent);
                    if probe==6{
                        let blocked=click(base.0.center(),|events|draw(true,false,events));
                        assert!(!blocked.2);
                    }
                    drop(draw);
                    assert_eq!(actions,if probe<5{1}else{0},"button hit probe {probe} scale {scale}");
                    assert_eq!(neighbors,if probe==5{1}else{0},"neighbor hit probe {probe} scale {scale}");
                }
            }
        }
        assert_native_navigation_strip();
    }

    // Actual idle paint, not merely a palette assertion.
    fn assert_native_navigation_strip(){
        use crate::ui_test_support::{begin_component_geometry,finish_component_geometry};
        let renderers:[fn(&mut egui::Ui,&[(&str,bool,bool)])->Option<usize>;4]=[
            crate::button::main_navigation_tabs,crate::button::page_tabs,
            |ui,labels|crate::button::management_tabs(ui,labels,None),crate::button::management_subtabs];
        for (kind,render) in renderers.into_iter().enumerate(){
            let ctx=test_context();
            let mut previous:Vec<Rect>=Vec::new();
            for selected in [0,1]{
                let screen=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(900.0,400.0));
                let mut header_slot=None;
                let output=ctx.run(egui::RawInput{screen_rect:Some(screen),..Default::default()},|ctx|{
                    begin_component_geometry();
                    egui::CentralPanel::default().show(ctx,|ui|{
                        let labels=[("등록된 계좌 선택",selected==0,true),("신규 계좌 등록",selected==1,true),("사용 불가",false,false)];
                        if kind==0{
                            // Same 62pt horizontal allocation and brand slot
                            // as the native global header.
                            use crate::ui_layout::geometry::SharedAllocationExt as _;
                            ui.shared_allocate_ui_with_layout(Vec2::new(ui.available_width(),theme::HEADER_HEIGHT),
                                egui::Layout::left_to_right(egui::Align::Center),|bar|{
                                let (_,brand)=bar.shared_allocate_space(Vec2::new(180.0,theme::HEADER_HEIGHT));
                                header_slot=Some(brand);
                                assert_eq!(render(bar,&labels),None);
                            });
                        }else{
                            assert_eq!(render(ui,&labels),None);
                        }
                    });
                });
                let samples=finish_component_geometry(screen);
                let buttons=samples.iter().filter(|s|s.role=="button").map(|s|s.rect).collect::<Vec<_>>();
                assert_eq!(buttons.len(),3);
                assert!(buttons.windows(2).all(|pair|(pair[0].right()-pair[1].left()).abs()<=0.5));
                for (a,b) in previous.iter().zip(&buttons){
                    crate::ui_test_support::assert_rect_geometry("selection invariant native tab",*a,*b,0.5);
                }
                previous=buttons.clone();
                let union=buttons.iter().copied().reduce(|a,b|a.union(b)).unwrap();
                if let Some(header)=header_slot{
                    assert!((union.center().y-header.center().y).abs()<=0.5,"main tabs must share the brand slot center");
                    assert!(union.top()>=header.top()+theme::HEADER_DRAG_STRIP-0.5,"tab hit area must avoid header drag strip");
                }
                fn collect(shape:&egui::Shape,clip:Rect,union:Rect,selected:Rect,expected_fill:egui::Color32,strip:&mut usize,active:&mut usize){
                    match shape{
                        egui::Shape::Rect(r)=>{
                            if r.fill==egui::Color32::from_rgb(34,34,36)&&r.stroke.width==0.0
                                &&r.rect.expand(0.5).contains_rect(union)&&clip.expand(0.5).contains_rect(union){
                                let inset=f32::from(theme::NAVIGATION_STRIP_INSET);
                                for gap in [union.left()-r.rect.left(),r.rect.right()-union.right(),
                                    union.top()-r.rect.top(),r.rect.bottom()-union.bottom()]{
                                    assert!((gap-inset).abs()<=0.5,"navigation strip inset {gap}, expected {inset}");
                                }
                                *strip+=1;
                            }
                            if r.fill==expected_fill&&r.stroke.width==0.0
                                &&(r.rect.left()-selected.left()).abs()<=0.5
                                &&(r.rect.right()-selected.right()).abs()<=0.5{*active+=1;}
                        }
                        egui::Shape::Vec(shapes)=>for s in shapes{collect(s,clip,union,selected,expected_fill,strip,active);},
                        _=>{},
                    }
                }
                let (mut strips,mut active)=(0,0);
                let expected_fill=egui::Color32::from_rgb(0x32,0x49,0x62);
                for shape in &output.shapes{collect(&shape.shape,shape.clip_rect,union,buttons[selected],expected_fill,&mut strips,&mut active);}
                assert_eq!(strips,1,"one resting shared navigation strip");
                assert_eq!(active,1,"selected tab must paint without a resting border");
            }
        }
    }

    #[test]
    fn actual_form_input_hit_area_focus_text_and_disabled_permissions(){
        use crate::input::{field,FieldKind};
        for kind in [FieldKind::Text,FieldKind::Address,FieldKind::Telephone,
            FieldKind::Quantity,FieldKind::Money]{
            for scale in [1.0_f32,1.25,1.5]{
                for probe in 0..8{
                    let ctx=test_context();
                    ctx.set_pixels_per_point(scale);
                    let mut value=String::new();
                    let mut draw=|enabled,parent,events|{
                        let mut frame=None;
                        let _=ctx.run(raw(&ctx,events),|ctx|{
                            egui::CentralPanel::default().show(ctx,|ui|{
                                let response=ui.add_enabled_ui(parent,|ui|field(ui,&mut value,kind,enabled)).inner;
                                frame=Some((response.rect,response.id,response.has_focus(),response.enabled()));
                            });
                        });
                        frame.unwrap()
                    };
                    let base=draw(true,true,vec![]);
                    let (pos,enabled,parent)=match probe{
                        0..=4=>(hit_probes(base.0)[probe],true,true),
                        5=>(egui::pos2(700.0,500.0),true,true),
                        6=>(base.0.center(),false,true),
                        _=>(base.0.center(),true,false)
                    };
                    let clicked=click(pos,|events|draw(enabled,parent,events));
                    let typed=draw(enabled,parent,vec![egui::Event::Text("7".into())]);
                    assert_layout_rects_invariant(&[("input",base.0)],&[("input",typed.0)]);
                    assert_eq!(clicked.1,typed.1);
                    assert_eq!(clicked.2,probe<5,"{kind:?} focus probe {probe} scale {scale}");
                    assert_eq!(typed.3,enabled&&parent);
                    drop(draw);
                    assert_eq!(value,if probe<5{"7"}else{""},
                        "{kind:?} text probe {probe} scale {scale}");
                }
            }
        }
    }

    #[test]
    fn clipped_controls_reject_clicks_in_hidden_half_of_allocation(){
        #[derive(Clone,Copy,Debug)]
        enum Control{Button,Input,Checkbox,Dropdown}
        for control in [Control::Button,Control::Input,Control::Checkbox,Control::Dropdown]{
            for scale in [1.0_f32,1.25,1.5]{
                for visible in [true,false]{
                    let ctx=test_context();
                    ctx.set_pixels_per_point(scale);
                    let mut actions=0;
                    let mut value=String::new();
                    let mut checked=false;
                    let mut draw=|clip:Option<Rect>,events|{
                        let mut frame=None;
                        let _=ctx.run(raw(&ctx,events),|ctx|{
                            egui::CentralPanel::default().show(ctx,|ui|{
                                if let Some(clip)=clip{ui.set_clip_rect(ui.clip_rect().intersect(clip));}
                                let response=match control{
                                    Control::Button=>crate::button::action_with_min_width(ui,
                                        "적용",theme::ButtonRole::Standard,true,180.0),
                                    Control::Input=>crate::input::field(ui,&mut value,crate::input::FieldKind::Text,true),
                                    Control::Checkbox=>checkbox(ui,&mut checked,"전체 배송 건을 선택합니다",true),
                                    Control::Dropdown=>crate::dropdown::management_dropdown_trigger(ui,"선불",180.0,true,None),
                                };
                                if response.clicked(){actions+=1;}
                                frame=Some((response.rect,response.interact_rect,response.has_focus()));
                            });
                        });
                        frame.unwrap()
                    };
                    let base=draw(None,vec![]);
                    let clip=Rect::from_min_max(egui::pos2(0.0,0.0),
                        egui::pos2(base.0.center().x,700.0));
                    let clipped=draw(Some(clip),vec![]);
                    assert_layout_rects_invariant(&[("allocation",base.0)],&[("allocation",clipped.0)]);
                    let expected=base.0.intersect(clip);
                    crate::ui_test_support::assert_rect_geometry("clipped hit region",clipped.1,expected,1.0);
                    let pos=egui::pos2(base.0.left()+base.0.width()*if visible{0.2}else{0.8},base.0.center().y);
                    let result=click(pos,|events|draw(Some(clip),events));
                    if matches!(control,Control::Input){
                        assert_eq!(result.2,visible,"{control:?}: clipped focus scale {scale}");
                        draw(Some(clip),vec![egui::Event::Text("7".into())]);
                    }
                    drop(draw);
                    if matches!(control,Control::Input){
                        assert_eq!(value,if visible{"7"}else{""});
                    }else{
                        assert_eq!(actions,if visible{1}else{0},"{control:?}: clipped activation scale {scale}");
                    }
                    if matches!(control,Control::Checkbox){assert_eq!(checked,visible);}
                }
            }
        }
    }

    #[derive(Clone,Copy,Debug)]
    enum Selector { Ordinary,Compact,Status }
    struct SelectFrame {
        trigger:Rect,
        next:Rect,
        outside:Rect,
        options:Vec<Rect>,
        enabled:bool,
    }
    fn select_frame(ctx:&egui::Context,kind:Selector,selected:&mut usize,
        enabled:bool,parent_enabled:bool,changes:&mut usize,
        events:Vec<egui::Event>)->SelectFrame{
        let mut frame=None;
        let _=ctx.run(raw(ctx,events),|ctx|{
            crate::ui_test_support::begin_component_geometry();
            crate::floating_notice::begin_page(ctx,"synthetic selectors");
            egui::CentralPanel::default().show(ctx,|ui|{
                ui.set_width(480.0);
                let labels=match kind{
                    Selector::Ordinary=>["그룹 A","그룹 B"],
                    Selector::Compact=>["선불","착불"],
                    Selector::Status=>["판매중","품절"],
                };
                let width=if matches!(kind,Selector::Compact){90.0}else{180.0};
                let colors=[theme::text_ink(theme::TextRole::Value,theme::TextState::Normal),theme::message_ink(theme::MessageInkRole::Danger)];
                let label=labels[*selected];
                let current_color=colors[*selected];
                let mut options=Vec::new();
                let choose=|menu:&mut Ui|{
                    for (i,label) in labels.into_iter().enumerate(){
                        let response=match kind{
                            Selector::Ordinary=>management_dropdown_option(menu,selected,i,label),
                            Selector::Compact=>management_dropdown_compact_option(
                                menu,selected,i,label,width),
                            Selector::Status=>management_status_dropdown_option(
                                menu,selected,i,label,colors[i]),
                        };
                        options.push(response.rect);
                        if response.changed(){*changes+=1;}
                    }
                };
                let trigger=ui.add_enabled_ui(parent_enabled,|ui|match kind{
                    Selector::Ordinary=>management_dropdown(ui,label,width,enabled,choose),
                    Selector::Compact=>management_dropdown_compact(ui,label,width,enabled,choose),
                    Selector::Status=>management_status_dropdown(
                        ui,label,width,enabled,current_color,choose),
                }).inner;
                let next=ui.allocate_exact_size(Vec2::new(80.0,36.0),Sense::hover()).0;
                let outside=Rect::from_min_size(egui::pos2(700.0,500.0),Vec2::splat(20.0));
                frame=Some(SelectFrame{trigger:trigger.rect,next,outside,options,
                    enabled:trigger.enabled()});
            });
        });
        let screen=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(900.0,700.0));
        let samples=crate::ui_test_support::finish_component_geometry(screen);
        crate::ui_test_support::assert_independent_control_hits(&samples,screen,"dropdown pointer frame");
        frame.expect("shared dropdown rendered")
    }
    fn same_select_slots(base:&SelectFrame,frame:&SelectFrame){
        assert_layout_rects_invariant(
            &[("trigger",base.trigger),("following row",base.next)],
            &[("trigger",frame.trigger),("following row",frame.next)]
        );
    }
    #[test]
    fn shared_dropdown_click_selection_escape_outside_and_disabled_keep_fixed_geometry(){
        for kind in [Selector::Ordinary,Selector::Compact,Selector::Status]{
            let ctx=test_context();
            let mut selected=0;
            let mut changes=0;
            let mut draw=|enabled,parent,events|select_frame(
                &ctx,kind,&mut selected,enabled,parent,&mut changes,events
            );
            let base=draw(true,true,vec![]);
            assert_eq!(base.trigger.height(),theme::ACTION_STANDARD_HEIGHT);
            assert!(base.options.is_empty());
            let opened=click(base.trigger.center(),|events|draw(true,true,events));
            same_select_slots(&base,&opened);
            assert_eq!(opened.options.len(),2,"{kind:?}: popup never opened");
            for option in &opened.options{
                assert_eq!(option.height(),28.0);
                if matches!(kind,Selector::Compact){assert_eq!(option.width(),90.0);}
            }
            assert!(opened.options[1].top()>=opened.options[0].bottom());
            let closed=click(opened.options[1].center(),|events|draw(true,true,events));
            assert!(closed.options.is_empty(),"{kind:?}: selecting must close popup");
            same_select_slots(&base,&closed);
            let reopened=click(base.trigger.center(),|events|draw(true,true,events));
            assert_eq!(reopened.options.len(),2);
            let unchanged=click(reopened.options[1].center(),|events|draw(true,true,events));
            assert!(unchanged.options.is_empty());
            let reopened=click(base.trigger.center(),|events|draw(true,true,events));
            assert_eq!(reopened.options.len(),2);
            draw(true,true,vec![egui::Event::Key{
                key:egui::Key::Escape,physical_key:None,pressed:true,repeat:false,
                modifiers:egui::Modifiers::NONE
            }]);
            let escaped=draw(true,true,vec![]);
            assert!(escaped.options.is_empty(),"{kind:?}: Escape must close popup");
            same_select_slots(&base,&escaped);
            let reopened=click(base.trigger.center(),|events|draw(true,true,events));
            assert_eq!(reopened.options.len(),2);
            let outside=click(base.outside.center(),|events|draw(true,true,events));
            assert!(outside.options.is_empty(),"{kind:?}: outside click must close popup");
            same_select_slots(&base,&outside);
            for (enabled,parent) in [(false,true),(true,false)]{
                let disabled=draw(enabled,parent,vec![]);
                assert!(!disabled.enabled);
                same_select_slots(&base,&disabled);
                let blocked=click(base.trigger.center(),|events|draw(enabled,parent,events));
                assert!(blocked.options.is_empty(),"{kind:?}: disabled trigger opened");
                same_select_slots(&base,&blocked);
            }
            drop(draw);
            assert_eq!(selected,1,"{kind:?}: selection was not retained");
            assert_eq!(changes,1,"{kind:?}: exactly one value change expected");
        }
    }

    #[test]
    fn actual_dropdown_trigger_and_option_hit_areas_cover_visible_interior(){
        for kind in [Selector::Ordinary,Selector::Compact,Selector::Status]{
            for scale in [1.0_f32,1.25,1.5]{
                for probe in 0..5{
                    let ctx=test_context();
                    ctx.set_pixels_per_point(scale);
                    let mut selected=0;
                    let mut changes=0;
                    let mut draw=|events|select_frame(&ctx,kind,&mut selected,true,true,&mut changes,events);
                    let base=draw(vec![]);
                    let opened=click(hit_probes(base.trigger)[probe],&mut draw);
                    same_select_slots(&base,&opened);
                    assert_eq!(opened.options.len(),2,
                        "{kind:?} trigger probe {probe} scale {scale}");
                    let closed=click(hit_probes(opened.options[1])[probe],&mut draw);
                    same_select_slots(&base,&closed);
                    assert!(closed.options.is_empty(),"{kind:?}: option probe {probe} did not close menu");
                    drop(draw);
                    assert_eq!(selected,1,"{kind:?}: wrong option selected at probe {probe}");
                    assert_eq!(changes,1,"{kind:?}: option must change exactly once");
                }
            }
        }
    }

    #[derive(Clone,Copy,Debug)]
    enum CheckKind{Ordinary,List,TableHeader,TableRow}
    struct CheckFrame{hit:Rect,next:Rect,id:egui::Id,enabled:bool}
    fn check_frame(ctx:&egui::Context,kind:CheckKind,checked:&mut bool,
        enabled:bool,parent_enabled:bool,changes:&mut usize,
        events:Vec<egui::Event>)->CheckFrame{
        let mut frame=None;
        let _=ctx.run(raw(ctx,events),|ctx|{
            crate::ui_test_support::begin_component_geometry();
            egui::CentralPanel::default().show(ctx,|ui|{
                ui.set_width(480.0);
                let response=ui.add_enabled_ui(parent_enabled,|ui|match kind{
                    CheckKind::Ordinary=>checkbox(ui,checked,"도서/산간",enabled),
                    CheckKind::List=>checkbox_list_row(ui,"recipient-1",checked,
                        "합성 수취인",enabled,36.0),
                    CheckKind::TableHeader|CheckKind::TableRow=>{
                        let height=if matches!(kind,CheckKind::TableHeader){
                            theme::MANAGEMENT_TABLE_HEADER_HEIGHT
                        }else{42.0};
                        let (cell,_)=ui.allocate_exact_size(Vec2::new(48.0,height),Sense::hover());
                        let area=if matches!(kind,CheckKind::TableHeader){
                            Rect::from_min_max(cell.min,egui::pos2(cell.right(),cell.bottom()-2.0))
                        }else{cell};
                        management_table_checkbox(ui,cell,area,checked,enabled,"select-row")
                    }
                }).inner;
                if response.changed(){*changes+=1;}
                let next=ui.allocate_exact_size(Vec2::new(80.0,36.0),Sense::hover()).0;
                frame=Some(CheckFrame{hit:response.rect,next,id:response.id,enabled:response.enabled()});
            });
        });
        let screen=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(900.0,700.0));
        let samples=crate::ui_test_support::finish_component_geometry(screen);
        crate::ui_test_support::assert_independent_control_hits(&samples,screen,"checkbox pointer frame");
        frame.expect("shared checkbox rendered")
    }
    #[test]
    fn actual_checkbox_hit_area_edges_and_outside_do_not_cross_activate(){
        for kind in [CheckKind::Ordinary,CheckKind::List,CheckKind::TableHeader,CheckKind::TableRow]{
            for scale in [1.0_f32,1.25,1.5]{
                for probe in 0..8{
                    let ctx=test_context();
                    ctx.set_pixels_per_point(scale);
                    let mut checked=false;
                    let mut changes=0;
                    let mut draw=|enabled,parent,events|check_frame(&ctx,kind,&mut checked,
                        enabled,parent,&mut changes,events);
                    let base=draw(true,true,vec![]);
                    let (pos,enabled,parent)=match probe{
                        0..=4=>(hit_probes(base.hit)[probe],true,true),
                        5=>(base.next.center(),true,true),
                        6=>(base.hit.center(),false,true),
                        _=>(base.hit.center(),true,false)
                    };
                    let current=click(pos,|events|draw(enabled,parent,events));
                    assert_layout_rects_invariant(&[("checkbox",base.hit),("following",base.next)],
                        &[("checkbox",current.hit),("following",current.next)]);
                    assert_eq!(base.id,current.id);
                    assert_eq!(current.enabled,enabled&&parent);
                    drop(draw);
                    assert_eq!(checked,probe<5,"{kind:?}: wrong checked state probe {probe} scale {scale}");
                    assert_eq!(changes,if probe<5{1}else{0},"{kind:?}: duplicate or stray activation");
                }
            }
        }
    }
    #[test]
    fn shared_checkbox_click_toggles_once_and_disabled_clicks_preserve_value(){
        for kind in [CheckKind::Ordinary,CheckKind::List,CheckKind::TableHeader,CheckKind::TableRow]{
            let ctx=test_context();
            let mut checked=false;
            let mut changes=0;
            let mut draw=|enabled,parent,events|check_frame(
                &ctx,kind,&mut checked,enabled,parent,&mut changes,events
            );
            let base=draw(true,true,vec![]);
            let same=|frame:&CheckFrame|{
                assert_eq!(frame.id,base.id,"{kind:?}: checkbox identity drift");
                assert_layout_rects_invariant(
                    &[("checkbox",base.hit),("following row",base.next)],
                    &[("checkbox",frame.hit),("following row",frame.next)]
                );
            };
            let on=click(base.hit.center(),|events|draw(true,true,events));
            same(&on);
            for (enabled,parent) in [(false,true),(true,false)]{
                let disabled=draw(enabled,parent,vec![]);
                assert!(!disabled.enabled);
                same(&disabled);
                let blocked=click(base.hit.center(),|events|draw(enabled,parent,events));
                same(&blocked);
            }
            drop(draw);
            assert!(checked,"{kind:?}: disabled click modified selection");
            assert_eq!(changes,1,"{kind:?}: expected one change");
            let off=click(base.hit.center(),|events|check_frame(
                &ctx,kind,&mut checked,true,true,&mut changes,events
            ));
            same(&off);
            assert!(!checked,"{kind:?}: second enabled click must uncheck");
            assert_eq!(changes,2,"{kind:?}: exactly two changes expected");
        }
    }
}

#[cfg(test)]
mod shared_tag_chip_contract_tests {
    #[test]
    fn client_search_tags_use_shared_chip_and_icon_action(){
        let source=include_str!("client_manager.rs");
        let editor=source.split("fn search_tag_editor(").nth(1).unwrap()
            .split("fn editor_fields(").next().unwrap();
        assert!(editor.contains("crate::ui_layout::tag_block_editor("));
        assert!(!editor.contains("take_delimited("));
        let brand=include_str!("brand_manager.rs");
        assert!(brand.contains("crate::ui_layout::tag_block_editor("));
        assert!(!brand.contains("쉼표 구분"));
        let layout=include_str!("ui_layout.rs");
        let shared=layout.split("fn tag_block_editor(").nth(1).unwrap()
            .split("\n}").next().unwrap();
        assert!(shared.contains("crate::popup::removable_tag_chip("));
        assert!(shared.contains("crate::button::action(entry,\"추가\""));
        assert!(!shared.contains("split("));
        assert!(!editor.contains("egui::Frame::new()"));
        assert!(!editor.contains("egui::Button::new("));
    }
}

#[cfg(test)]
mod shared_general_screen_audit_tests {
    use super::*;

    // Ownership is per primitive, not a blanket exemption for all
    // component files. Specialised renderers may compose shared controls.
    const PRIMITIVES:&[(&str,&[&str])]=&[
        ("Button::new(",&["button/mod.rs","dropdown/mod.rs"]),
        ("Frame::new(",&["theme.rs","card/mod.rs"]),
        ("TextEdit::singleline(",&["input/mod.rs"]),
        ("TextEdit::multiline(",&["input/mod.rs"]),
        ("Checkbox::new(",&["checkbox/mod.rs"]),
        ("RadioButton::new(",&["checkbox/mod.rs"]),
        ("ComboBox::",&["dropdown/mod.rs"]),
        (".button(",&[]),(".checkbox(",&[]),
        (".text_edit_singleline(",&[]),(".text_edit_multiline(",&[]),
        (".collapsing(",&[]),("CollapsingHeader::new(",&["button/mod.rs"]),
        ("Window::new(",&["overlay.rs"]),
        ("ScrollArea::vertical(",&["scrollbar/mod.rs"]),
        ("ScrollArea::horizontal(",&["scrollbar/mod.rs"]),
        ("ScrollArea::both(",&["scrollbar/mod.rs"]),
        ("ScrollStyle::solid(",&["scrollbar/mod.rs"]),
        ("ScrollStyle::floating(",&["scrollbar/mod.rs"]),
        ("Slider::new(",&["input/mod.rs"]),("Grid::new(",&["navigation.rs"]),
    ];
    fn primitive_violations(name:&str,source:&str)->Vec<String>{
        let mut violations=Vec::new();
        for (index,line) in source.lines().enumerate(){
            let code=line.trim_start();
            if code.starts_with("//")||code.starts_with("/*")||code.starts_with('*'){continue;}
            let code=code.split("//").next().unwrap_or("");
            let compact=code.split_whitespace().collect::<String>();
            for &(token,owners) in PRIMITIVES{
                if owners.contains(&name){continue;}
                for (pos,_) in compact.match_indices(token){
                    // Match the owning Rust identifier, not a suffix of
                    // another constructor such as RadioButton::new.
                    let previous=compact[..pos].chars().next_back();
                    let embedded=!token.starts_with('.')&&previous.is_some_and(|ch|ch.is_alphanumeric()||ch=='_');
                    if !embedded&&!compact[..pos].contains('"'){
                        violations.push(format!("{name}:{}: {token}",index+1));
                    }
                }
            }
        }
        violations
    }
    fn scan(root:&std::path::Path,path:&std::path::Path,violations:&mut Vec<String>){
        for entry in std::fs::read_dir(path).expect("read egui source directory"){
            let p=entry.expect("source entry").path();
            if p.is_dir(){scan(root,&p,violations);continue;}
            if p.extension().and_then(|v|v.to_str())!=Some("rs"){continue;}
            let name=p.strip_prefix(root).unwrap().to_string_lossy().replace('\\',"/");
            if name.ends_with("regression_tests.rs")||name=="ui_regressions.rs"||name=="ui_test_support.rs"{continue;}
            let source=std::fs::read_to_string(&p).expect("read source");
            if source.starts_with("#![cfg(test)]"){continue;}
            let source=crate::ui_test_support::production_source_for_contract(&source);
            violations.extend(primitive_violations(&name,&source));
        }
    }
    #[test]
    fn primitive_ownership_rejects_bypasses_but_allows_implementations(){
        assert!(primitive_violations("button/mod.rs","egui::Button::new(label);").is_empty());
        assert!(primitive_violations("checkbox/mod.rs","egui::RadioButton::new(true,label);").is_empty());
        assert_eq!(primitive_violations("settings_view.rs","egui::RadioButton::new(true,label);").len(),1);
        assert_eq!(primitive_violations("checkbox/mod.rs","egui::Button::new(label);").len(),1);
        assert_eq!(primitive_violations("button/mod.rs","egui::TextEdit::singleline(value);").len(),1);
        assert_eq!(primitive_violations("review_panel.rs","ui.collapsing(label, |ui| {});").len(),1);
        assert_eq!(primitive_violations("settings_view.rs","egui::ScrollArea::vertical();").len(),1);
        assert!(primitive_violations("review_panel.rs","crate::button::collapsing_header(label);").is_empty());
    }
    #[test]
    fn new_and_existing_screen_modules_use_shared_controls_and_surfaces(){
        let mut violations=Vec::new();
        let root=std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        scan(&root,&root,&mut violations);
        assert!(violations.is_empty(),"general screen UI bypass:\n{}",violations.join("\n"));
    }


    #[test]
    fn all_reception_source_entry_points_share_the_native_editor_configuration(){
        let source=include_str!("main.rs");
        let manual=include_str!("manual_source_view.rs");
        let components=include_str!("input/mod.rs");
        assert_eq!(source.matches("crate::input::reception_source_text_edit(").count(),3);
        assert!(!source.contains("TextEdit::multiline("));
        assert!(components.contains(
            ".margin(egui::Margin::same(theme::SOURCE_DOCUMENT_TEXT_MARGIN))"
        ));
        assert!(manual.contains("theme::SOURCE_DOCUMENT_TEXT_MARGIN"));
        assert_eq!(theme::RECEPTION_PANE_PADDING_Y,8.0);
        assert_eq!(theme::SECTION_PADDING,12.0);
        assert_eq!(theme::SOURCE_DOCUMENT_TEXT_MARGIN,4);
        assert!(theme::SOURCE_DOCUMENT_TEXT_MARGIN as f32 >=
            theme::SOURCE_BLOCK_HORIZONTAL_PADDING+theme::LINKED_PREVIEW_BORDER_WIDTH);
    }
}

#[cfg(test)]
pub(crate) mod general_screen_geometry_tests {
    use super::*;
    use std::sync::Arc;
    use crate::ui_test_support::{Sample,TRACE,record};
    use crate::gateway::{BandoGateway,ReadOperation};
    use crate::preview_store::WorkingSource;
    use serde_json::Value;
    // No files, network or database are accessed by fixture read workers.
    struct GeometryGateway;
    impl BandoGateway for GeometryGateway{
        fn product_write_enabled(&self)->bool{true}
        fn load_catalog(&self)->Result<Value,String>{Err("isolated fixture".into())}
        fn load_working_source(&self)->Result<WorkingSource,String>{Err("isolated fixture".into())}
        fn save_working_source(&self,_:&WorkingSource)->Result<u64,String>{Err("read only fixture".into())}
        fn execute(&self,_:ReadOperation,_:Value)->Result<Value,String>{Err("isolated fixture".into())}
    }
    fn render(ctx:&egui::Context,screen:Vec2,work:Rect,page:impl FnMut(&mut Ui))->Vec<Sample>{
        render_observed(ctx,screen,work,page,|_,_|{})
    }
    fn render_observed(ctx:&egui::Context,screen:Vec2,work:Rect,
        mut page:impl FnMut(&mut Ui),mut observe:impl FnMut(usize,&[Sample]))->Vec<Sample>{
        crate::ui_test_support::enable_unaligned_diagnostics(ctx);
        let mut measured=Vec::new();
        // egui solid scrollbars interpolate their reserved space. Three
        // frames at 60 Hz captured different fractions (e.g. 8.75/10pt)
        // depending on whether an existing scrollbar was already visible.
        // Advance actual input time, keep the normal production animation,
        // and require the last two measured frames to agree. This is a
        // settled-state check, NOT a relaxation of the 0.5pt tolerance.
        let mut time=ctx.input(|input|input.time);
        for frame in 0..12{
            time+=0.05;
            TRACE.with(|trace|*trace.borrow_mut()=Some(Vec::new()));
            crate::ui_test_support::begin_component_geometry();
            let output=ctx.run(egui::RawInput{
                screen_rect:Some(Rect::from_min_size(egui::Pos2::ZERO,screen)),
                time:Some(time),predicted_dt:0.05,
                ..Default::default()
            },|ctx|{
                // Keep only the final pass if egui requests a sizing rerun.
                crate::ui_test_support::begin_component_geometry();
                egui::CentralPanel::default().show(ctx,|root|{
                    let mut host=root.new_child(egui::UiBuilder::new()
                        .id_salt("actual-management-page")
                        .max_rect(work).layout(Layout::top_down(Align::Min)));
                    host.set_clip_rect(work);
                    host.set_width(work.width());
                    page(&mut host);
                    record("page content",host.min_rect());
                });
            });
            let next=TRACE.with(|trace|trace.borrow_mut().take().unwrap());
            let components=crate::ui_test_support::finish_component_geometry(Rect::from_min_size(egui::Pos2::ZERO,screen));
            crate::ui_test_support::assert_independent_control_hits(&components,
                Rect::from_min_size(egui::Pos2::ZERO,screen),
                &format!("{} {screen:?} frame {frame}",std::thread::current().name().unwrap_or("management page")));
            crate::ui_test_support::assert_no_unaligned(&output,&format!("{} {screen:?} frame {frame}",std::thread::current().name().unwrap_or("management page")));
            if frame==11&&next.iter().any(|(role,_)|*role=="top content"){
                assert!(!components.is_empty(),"actual management page did not reach a shared component renderer");
                if next.iter().any(|(role,_)|*role=="table perimeter"){
                    crate::ui_test_support::assert_component_roles(&components,&["table"]);
                }
            }
            observe(frame,&next);
            if frame==11{
                let slots=|trace:&[Sample]|trace.iter().copied().filter(|(role,_)|
                    matches!(*role,"top content"|"master card"|"section card"|"table header"|"toolbar transition"|"scroll rail"|"row viewport"|"account viewport")).collect::<Vec<_>>();
                assert_layout_rects_invariant(&slots(&measured),&slots(&next));
            }
            measured=next;
        }
        measured
    }
    // Separate native cases: one failing form must not prevent the other
    // six forms from reporting their own outcomes in the same test run.
    fn assert_actual_settings_maximum_form(kind:usize){
        use crate::ui_test_support::{begin_component_geometry,finish_component_geometry,assert_rect_geometry};
        // Tall logical work areas distinguish insufficient reservations from
        // legitimate overflow. Change conditional content in the same window.
            for (width,scale) in [1000.0,620.0,420.0].into_iter().flat_map(|width|[1.0,1.25,1.5,2.0].into_iter().map(move |scale|(width,scale))){
                let ctx=test_context();
                let gateway:Arc<dyn BandoGateway>=Arc::new(GeometryGateway);
                let mut page=crate::settings_view::SettingsView::geometry_registry_fixture(
                    Arc::clone(&gateway),ctx.clone(),1,2,false);
                page.geometry_open_scroll_form(kind);
                let screen=Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(width,1500.0));
                let area=screen.shrink(12.0);
                let mut baseline:Option<(Rect,Rect,Rect)>=None;
                for expanded in [false,true,false]{
                    page.geometry_maximum_form_variant(kind,expanded);
                    for frame in 0..12{
                        let mut raw=egui::RawInput{screen_rect:Some(screen),
                            time:Some(ctx.input(|input|input.time)+0.05),predicted_dt:0.05,..Default::default()};
                        raw.viewports.get_mut(&raw.viewport_id).unwrap().native_pixels_per_point=Some(scale);
                        let output=ctx.run(raw,|ctx|{
                            begin_component_geometry();
                            egui::CentralPanel::default().show(ctx,|_|{});
                            page.geometry_draw_scroll_form(ctx,area,Arc::clone(&gateway));
                        });
                        let samples=finish_component_geometry(screen);
                        if frame<10{continue;}
                        let form=samples.iter().find(|s|s.role=="stable form viewport")
                            .and_then(|s|s.form).expect("real settings form");
                        assert!((form.outer.right()-form.inner.right()).abs()<=1.0,
                            "form {kind}/{width}/{scale}/{expanded}: outer rail despite ample workspace; outer={:?} inner={:?}, sections/status={:?}",
                            form.outer,form.inner,samples.iter().filter(|s|matches!(s.role,"editor section group"|"editor section stack"|"settings editor status")).map(|s|(s.role,s.rect,s.clip)).collect::<Vec<_>>());
                        let labels=samples.iter().filter(|s|s.role=="form label"&&s.form.is_some()).collect::<Vec<_>>();
                        let dividers=samples.iter().filter(|s|s.role=="editor grid divider").collect::<Vec<_>>();
                        if kind!=3{assert!(!labels.is_empty()&&!dividers.is_empty(),"form {kind} requires actual grid dividers");}
                        fn collect_grid_paint(shape:&egui::Shape,clip:Rect,out:&mut Vec<(Rect,Rect)>){
                            match shape{
                                egui::Shape::Rect(r) if r.fill==egui::Color32::from_rgb(59,57,65)
                                    &&(r.rect.width()-1.0).abs()<=0.5=>out.push((r.rect,clip)),
                                egui::Shape::Vec(shapes)=>for shape in shapes{collect_grid_paint(shape,clip,out);},
                                _=>{},
                            }
                        }
                        let mut paint=Vec::new();
                        for shape in &output.shapes{collect_grid_paint(&shape.shape,shape.clip_rect,&mut paint);}
                        for divider in &dividers{
                            assert_eq!(paint.iter().filter(|(rect,clip)|
                                (rect.left()-divider.rect.left()).abs()<=0.5
                                &&(rect.top()-divider.rect.top()).abs()<=0.5
                                &&(rect.bottom()-divider.rect.bottom()).abs()<=0.5
                                &&clip.expand(0.5).contains_rect(divider.rect.intersect(divider.clip))).count(),1,
                                "native divider paint must match the recorded clipped span");
                            let owners=samples.iter().filter(|s|s.role=="editor section group"&&s.rect.expand(0.5).contains_rect(divider.rect)).count();
                            assert_eq!(owners,1,"divider belongs to one actual group");
                            assert!((divider.rect.width()-1.0).abs()<=0.5);
                            assert!(form.inner.expand(0.5).contains_rect(divider.rect));
                            assert!(divider.clip.expand(0.5).contains_rect(divider.rect));
                            assert!(labels.iter().any(|label|
                                (divider.rect.left()-label.rect.right()-11.0).abs()<=0.5
                                &&divider.rect.top()<=label.rect.top()+0.5
                                &&divider.rect.bottom()>=label.rect.bottom()-0.5));
                        }
                        for label in &labels{
                            assert_eq!(dividers.iter().filter(|divider|
                                (divider.rect.left()-label.rect.right()-11.0).abs()<=0.5
                                &&divider.rect.top()<=label.rect.top()+0.5
                                &&divider.rect.bottom()>=label.rect.bottom()-0.5).count(),1,
                                "each actual field belongs to exactly one divider run");
                        }
                        let header=samples.iter().find(|s|s.role=="popup"&&s.rect.bottom()<=form.outer.top()+0.5)
                            .expect("fixed header").rect;
                        let footer=samples.iter().rev().find(|s|s.role=="popup").expect("fixed footer").rect;
                        if let Some((h,b,f))=baseline{
                            assert_rect_geometry("maximum header",header,h,0.5);
                            assert_rect_geometry("maximum body",form.outer,b,0.5);
                            assert_rect_geometry("maximum footer",footer,f,0.5);
                        }else{baseline=Some((header,form.outer,footer));}
                        for sample in samples.iter().filter(|s|matches!(s.role,"editor section group"|"editor interview question"|"settings editor status")
                            ||s.form.is_some()&&matches!(s.role,"input"|"dropdown"|"button"|"checkbox")){
                            assert!(form.inner.expand(0.5).contains_rect(sample.rect)
                                &&sample.clip.expand(0.5).contains_rect(sample.rect),
                                "form {kind}/{width}/{scale}/{expanded}: clipped maximum content {} {:?}; inner={:?}, clip={:?}",sample.role,sample.rect,form.inner,sample.clip);
                        }
                    }
                }
            }
    }

    #[test]
    fn actual_settings_maximum_forms_keep_chrome_and_hide_unneeded_outer_rail_business(){
        assert_actual_settings_maximum_form(0);
    }

    #[test]
    fn actual_settings_maximum_forms_keep_chrome_and_hide_unneeded_outer_rail_dispatch(){
        assert_actual_settings_maximum_form(1);
    }

    #[test]
    fn actual_settings_maximum_forms_keep_chrome_and_hide_unneeded_outer_rail_sender(){
        assert_actual_settings_maximum_form(2);
    }

    #[test]
    fn actual_settings_maximum_forms_keep_chrome_and_hide_unneeded_outer_rail_channel(){
        assert_actual_settings_maximum_form(3);
    }

    #[test]
    fn actual_settings_maximum_forms_keep_chrome_and_hide_unneeded_outer_rail_account_transfer(){
        assert_actual_settings_maximum_form(4);
    }

    #[test]
    fn actual_settings_maximum_forms_keep_chrome_and_hide_unneeded_outer_rail_dispatch_transfer(){
        assert_actual_settings_maximum_form(5);
    }

    #[test]
    fn actual_settings_maximum_forms_keep_chrome_and_hide_unneeded_outer_rail_sender_transfer(){
        assert_actual_settings_maximum_form(6);
    }

    #[test]
    fn actual_sender_contact_pair_and_dispatch_default_owner(){
        use crate::ui_test_support::painted_text_rects;
        let ctx=test_context();
        let gateway:Arc<dyn BandoGateway>=Arc::new(GeometryGateway);
        let mut page=crate::settings_view::SettingsView::geometry_registry_fixture(Arc::clone(&gateway),ctx.clone(),7,1,false);
        page.geometry_seed_default_sender();
        let screen=Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(1000.0,1000.0));
        let area=screen.shrink(12.0);
        let draw=|page:&mut crate::settings_view::SettingsView,events:Vec<egui::Event>|ctx.run(
            egui::RawInput{screen_rect:Some(screen),time:Some(ctx.input(|i|i.time)+0.05),events,..Default::default()},|ctx|{
                egui::CentralPanel::default().show(ctx,|_|{});
                page.geometry_draw_scroll_form(ctx,area,Arc::clone(&gateway));
            });
        let click=|page:&mut crate::settings_view::SettingsView,label:&str|{
            let output=draw(page,vec![]);
            let pos=painted_text_rects(&output,label).into_iter()
                .find(|(rect,clip)|clip.expand(0.5).contains_rect(*rect))
                .unwrap_or_else(||panic!("missing editor control: {label}")).0.center();
            let _=draw(page,vec![egui::Event::PointerMoved(pos)]);
            for pressed in [true,false]{
                let _=draw(page,vec![egui::Event::PointerButton{pos,button:egui::PointerButton::Primary,pressed,modifiers:egui::Modifiers::NONE}]);
            }
        };
        for (phone,mobile,expected) in [(" ","",2),("02-1111-2222","",0),("","010-1111-2222",0)]{
            page.geometry_open_sender_required(phone,mobile);
            for _ in 0..4{let _=draw(&mut page,vec![]);}
            let output=draw(&mut page,vec![]);
            let stars=painted_text_rects(&output,"*");
            assert_eq!(stars.len(),expected);
            for (label,(star,_)) in ["전화번호","휴대폰 번호"].into_iter().zip(stars){
                let (caption,_)=painted_text_rects(&output,label)[0];
                assert!(star.center().x<caption.left() && (star.center().y-caption.center().y).abs()<7.0);
            }
            assert!(painted_text_rects(&output,"송하인 이름, 주소 및 연락처를 입력하세요.").is_empty());
            assert!(painted_text_rects(&output,"기본 송하인으로 사용할 출고지").is_empty());
            if expected==2{
                click(&mut page,"적용");
                assert!(page.has_sender_modal());
                click(&mut page,"취소");
            }else if !phone.trim().is_empty(){
                click(&mut page,"적용");
                assert!(!page.has_sender_modal());
                assert_eq!(page.geometry_dispatch_fulfillment_state().0["senderId"],"sender-0");
            }else{click(&mut page,"취소");}
        }
        page.geometry_open_dispatch_detail(0);
        for _ in 0..4{let _=draw(&mut page,vec![]);}
        let output=draw(&mut page,vec![]);

        assert!(painted_text_rects(&output,"기본 송하인").is_empty(),"outlet defaults are no longer editable");
        click(&mut page,"적용");
        assert!(page.geometry_dispatch_fulfillment_state().1.is_none());
        assert_eq!(page.geometry_dispatch_fulfillment_state().0["senderId"],"sender-0","untouched historical field survives");
    }


    #[test]
    fn actual_current_channel_tabs_preserve_draft_and_close_only_on_valid_apply(){
        use crate::ui_test_support::{begin_component_geometry,finish_component_geometry,painted_text_rects,assert_rect_geometry};
        let ctx=test_context();
        // This interaction test locates controls by painted text on the very
        // first frame. The new-question paint timeline has its own test.
        crate::ui_effects::set_level(&ctx,crate::ui_effects::EffectLevel::Off);
        let gateway:Arc<dyn BandoGateway>=Arc::new(GeometryGateway);
        let mut page=crate::settings_view::SettingsView::geometry_registry_fixture(Arc::clone(&gateway),ctx.clone(),4,2,false);
        let screen=Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(1920.0,1080.0));
        let area=screen.shrink(12.0);
        let draw=|page:&mut crate::settings_view::SettingsView,events:Vec<egui::Event>|{
            let output=ctx.run(egui::RawInput{screen_rect:Some(screen),time:Some(ctx.input(|i|i.time)+0.05),
                predicted_dt:0.05,events,..Default::default()},|ctx|{
                begin_component_geometry();
                egui::CentralPanel::default().show(ctx,|_|{});
                page.geometry_draw_scroll_form(ctx,area,Arc::clone(&gateway));
                crate::floating_notice::show(ctx);
            });
            (output,finish_component_geometry(screen))
        };
        let assert_blocks=|samples:&[crate::ui_test_support::ComponentGeometry],count|{
            let blocks=samples.iter().filter(|s|s.role=="editor interview question").collect::<Vec<_>>();
            assert_eq!(blocks.len(),count);
            let tabs=samples.iter().find(|s|s.role=="modal navigation tabs").unwrap();
            let first_gap=blocks[0].rect.top()-tabs.rect.bottom();
            assert!((first_gap-20.0).abs()<=0.5,"tab-to-first-question gap: {first_gap}");
            for pair in blocks.windows(2){
                let gap=pair[1].rect.top()-pair[0].rect.bottom();
                assert!((gap-12.0).abs()<=0.5,"question-to-question gap: {gap}");
            }
        };
        let click_at=|page:&mut crate::settings_view::SettingsView,pos:egui::Pos2|{
            let _=draw(page,vec![egui::Event::PointerMoved(pos)]);
            for pressed in [true,false]{
                let _=draw(page,vec![egui::Event::PointerButton{pos,button:egui::PointerButton::Primary,pressed,modifiers:egui::Modifiers::NONE}]);
            }
        };
        let click=|page:&mut crate::settings_view::SettingsView,label:&str|{
            let (mut output,mut samples)=draw(page,vec![]);
            let locate=|output:&egui::FullOutput|painted_text_rects(output,label).into_iter()
                .find(|(rect,clip)|rect.is_positive()&&clip.expand(0.5).contains_rect(*rect))
                .map(|(rect,_)|rect.center());
            let mut pos=locate(&output);
            for direction in [-1.0,1.0]{
                for _ in 0..6{
                    if pos.is_some(){break;}
                    let form=samples.iter().find(|s|s.role=="stable form viewport").expect("native scroll form");
                    let pointer=egui::pos2(form.rect.left()+4.0,form.rect.top()+10.0);
                    (output,samples)=draw(page,vec![egui::Event::PointerMoved(pointer),
                        egui::Event::MouseWheel{unit:egui::MouseWheelUnit::Point,
                            delta:egui::vec2(0.0,120.0*direction),modifiers:egui::Modifiers::NONE}]);
                    pos=locate(&output);
                }
            }
            click_at(page,pos.unwrap_or_else(||panic!("unreachable interview control: {label}")));
        };
        let original=page.geometry_current_channel_state().0.clone();
        page.geometry_open_current_channel(false);
        for _ in 0..4{let _=draw(&mut page,vec![]);}
        let (initial,geometry)=draw(&mut page,vec![]);
        assert!(painted_text_rects(&initial,"다음").is_empty());
        let form=geometry.iter().find(|sample|sample.role=="stable form viewport").and_then(|s|s.form).unwrap().outer;
        let first_tab=geometry.iter().find(|sample|sample.role=="modal navigation tabs").unwrap().rect;
        let original_heading=painted_text_rects(&initial,"이 판매 경로에서는")[0].0;
        assert!(painted_text_rects(&initial,"판매 경로 이름").is_empty());
        assert!(!painted_text_rects(&initial,"적용").is_empty());
        assert!(page.geometry_current_channel_state().1.is_some());
        assert_eq!(page.geometry_current_channel_state().0,&original);
        page.geometry_select_channel_transaction("B2C");
        let (sender,sender_geometry)=draw(&mut page,vec![]);
        assert_blocks(&sender_geometry,2);
        let sender_prompt=painted_text_rects(&sender,"택배 송장의 보내는 사람은")[0].0;
        let sender_block=sender_geometry.iter().filter(|s|s.role=="editor interview question").nth(1).unwrap();
        assert!(sender_block.rect.contains(sender_prompt.center()),"sender is the second shared question on tab 1");
        assert!(painted_text_rects(&sender,"이 경로의 주문은").is_empty(),"intake waits for the sender answer");
        assert!(painted_text_rects(&sender,"매 주문마다 직접 선택합니다.").is_empty(),"fresh draft has no preselected answer");
        click(&mut page,"누구로 미리 선택할까요?");
        let (sender_menu,_)=draw(&mut page,vec![]);
        let answer=painted_text_rects(&sender_menu,"매 주문마다 직접 선택합니다.")[0].0.center();
        let click_answer=|pressed|egui::Event::PointerButton{pos:answer,button:egui::PointerButton::Primary,
            pressed,modifiers:egui::Modifiers::NONE};
        let _=draw(&mut page,vec![egui::Event::PointerMoved(answer)]);
        let _=draw(&mut page,vec![click_answer(true)]);
        let (sender_release,_)=draw(&mut page,vec![click_answer(false)]);
        assert!(painted_text_rects(&sender_release,"이 경로의 주문은").is_empty(),
            "the sender click frame must not introduce the following current question");
        let (sources,geometry)=draw(&mut page,vec![]);
        assert!(!painted_text_rects(&sources,"이 경로의 주문은").is_empty(),"per-order answer unlocks intake");
        let after=geometry.iter().find(|sample|sample.role=="stable form viewport").and_then(|s|s.form).unwrap().outer;
        assert_rect_geometry("source reveal retains modal slot",form,after,0.5);
        assert_rect_geometry("source reveal retains first question",original_heading,painted_text_rects(&sources,"이 판매 경로에서는")[0].0,0.5);
        assert!(painted_text_rects(&sources,"어느 쇼핑몰에서 받나요?").is_empty());
        assert!(painted_text_rects(&sources,"카페24 자사몰에서 받습니다.").is_empty());
        let fixed_names=["이 판매 경로에서는","이 경로의 주문은","취소","적용","닫기"];
        let assert_persistent=|output:&egui::FullOutput|{
            for label in fixed_names{
                assert_rect_geometry(label,painted_text_rects(&sources,label)[0].0,painted_text_rects(output,label)[0].0,0.5);
            }
        };
        assert!(painted_text_rects(&sources,"카카오톡으로 받습니다.").is_empty());
        click(&mut page,"어디에서 받나요?");
        click(&mut page,"쇼핑몰 주문 내역에서 확인합니다. (미구현)");
        let (unavailable,_)=draw(&mut page,vec![]);
        assert_persistent(&unavailable);
        assert!(painted_text_rects(&unavailable,"어느 쇼핑몰에서 받나요?").is_empty());
        assert!(painted_text_rects(&unavailable,"주문 파일을 불러옵니다.").is_empty());
        assert!(!painted_text_rects(&unavailable,"거래처나 고객에게 직접 받습니다.").is_empty(),"disabled row neither selects nor closes the menu");
        click(&mut page,"거래처나 고객에게 직접 받습니다.");
        let (direct,direct_geometry)=draw(&mut page,vec![]);
        assert_blocks(&direct_geometry,4);
        assert_persistent(&direct);
        let text_rect=|label:&str|painted_text_rects(&direct,label)[0].0;
        let first=text_rect("카카오톡으로 받습니다.");
        let next=text_rect("전화로 받습니다.");
        let last=text_rect("종이 발주서나 쪽지로 받습니다.");
        assert!(painted_text_rects(&direct,"선택 완료").is_empty(),"unavailable selection action stays hidden");
        for gap in [next.top()-first.bottom(),last.top()-next.bottom()]{
            assert!((7.0..=25.0).contains(&gap),"checkbox gap must stay compact: {gap}");
        }
        click(&mut page,"카카오톡으로 받습니다.");
        let (selected,selected_geometry)=draw(&mut page,vec![]);
        for (before,after) in direct_geometry.iter().filter(|s|s.role=="editor interview question")
            .zip(selected_geometry.iter().filter(|s|s.role=="editor interview question")){
            assert!((before.rect.top()-after.rect.top()).abs()<=0.5);
            if before.rect.contains(first.center()){
                assert!(after.rect.height()>=before.rect.height()+crate::theme::ACTION_STANDARD_HEIGHT-0.5,
                    "selection confirmation grows the question block only when visible");
            }else{
                assert_rect_geometry("earlier question stays fixed",before.rect,after.rect,0.5);
            }
        }
        assert_rect_geometry("first checkbox stays fixed",first,painted_text_rects(&selected,"카카오톡으로 받습니다.")[0].0,0.5);
        let footer=painted_text_rects(&selected,"선택 완료")[0].0;
        assert!((7.0..=25.0).contains(&(footer.top()-last.bottom())));
        click(&mut page,"휴대전화 문자로 받습니다.");
        assert_eq!(page.geometry_current_channel_state().1.unwrap().1["intakeSources"],serde_json::json!(["kakao","sms"]));
        assert_eq!(page.geometry_current_channel_state().1.unwrap().0,0);
        assert!(painted_text_rects(&draw(&mut page,vec![]).0,"주문 파일을 불러옵니다.").is_empty());
        click(&mut page,"선택 완료");
        click(&mut page,"2  출고지");
        assert_eq!(page.geometry_current_channel_state().1.unwrap().0,0);
        let (registration,question_geometry)=draw(&mut page,vec![]);
        assert_blocks(&question_geometry,5);
        assert!(painted_text_rects(&registration,"다음").is_empty());
        let (apply_button,_)=painted_text_rects(&registration,"적용")[0];
        assert!(painted_text_rects(&registration,"이전").is_empty());
        click(&mut page,"주문 파일을 불러옵니다.");
        assert_eq!(page.geometry_current_channel_state().1.unwrap().1["registrationMethods"],serde_json::json!(["file"]));
        assert!(painted_text_rects(&draw(&mut page,vec![]).0,"다음").is_empty());
        assert_eq!(page.geometry_current_channel_state().1.unwrap().0,0);
        click(&mut page,"선택 완료");
        let (answered,answered_geometry)=draw(&mut page,vec![]);
        let answered_groups=answered_geometry.iter().filter(|s|s.role=="editor interview question").collect::<Vec<_>>();
        assert_eq!(answered_groups.len(),5);
        for (index,title) in [(3,"어떤 방법으로 주문을 받나요?"),(4,"이 경로로 받은 주문은 어떻게 등록하나요?")]{
            let top=painted_text_rects(&answered,title)[0].0.top();
            assert!(top-answered_groups[index].rect.top()>=14.0,"title needs a top inset: {title}");
        }
        let (next_button,_)=painted_text_rects(&answered,"다음")[0];
        let next_gap=next_button.top()-answered_groups[4].rect.bottom();
        assert!((0.0..=24.0).contains(&next_gap)&&next_button.bottom()<apply_button.top(),"next must sit directly underneath the last question: {next_gap}");
        assert_blocks(&answered_geometry,5);
        click(&mut page,"다음");
        assert_eq!(page.geometry_current_channel_state().1.unwrap().0,1);
        let (shipping,_)=draw(&mut page,vec![]);
        let heading="상품이 출고되는 장소를 선택합니다. (여러 개 선택 가능)";
        assert!(!painted_text_rects(&shipping,heading).is_empty());
        for moved in ["택배 운임표에 적힌 금액은","상품 가격과 택배비 계산 예시 보기","고객에게 보낼 메시지에 어떤 이름을 넣을까요?","다음"]{
            assert!(painted_text_rects(&shipping,moved).is_empty(),"premature shipping question: {moved}");
        }
        click(&mut page,"3  가격 및 결제");
        assert_eq!(page.geometry_current_channel_state().1.unwrap().0,1,"pricing remains locked until an origin is confirmed");
        let (shipping,_)=draw(&mut page,vec![]);
        let checkbox_x=painted_text_rects(&shipping,"사용")[0].0.center().x;
        let parcel_y=painted_text_rects(&shipping,"검증 공장")[0].0.center().y;
        click_at(&mut page,egui::pos2(checkbox_x,parcel_y));
        assert_eq!(page.geometry_current_channel_state().1.unwrap().1["dispatchLocationIds"],serde_json::json!(["location-1"]));
        if painted_text_rects(&draw(&mut page,vec![]).0,"다음").is_empty(){
            click(&mut page,"선택 완료");
        }
        click(&mut page,"다음");
        assert_eq!(page.geometry_current_channel_state().1.unwrap().0,2);
        let (price_question,price_geometry)=draw(&mut page,vec![]);
        assert_eq!(price_geometry.iter().filter(|s|s.role=="editor interview question").count(),1);
        assert!(!price_geometry.iter().any(|s|s.role=="editor section boundary"));
        assert!(!painted_text_rects(&price_question,"어떻게 정하나요?").is_empty());
        assert!(painted_text_rects(&price_question,"상품 가격").is_empty());
        assert!(painted_text_rects(&price_question,"주문마다 견적을 내서 정합니다.").is_empty());
        assert!(page.geometry_current_channel_state().1.unwrap().1["policy"]["pricing"].is_null());
        assert!(painted_text_rects(&price_question,"다음").is_empty());
        assert_eq!(page.geometry_current_channel_state().1.unwrap().0,2);
        assert!(painted_text_rects(&price_question,"부가세가 포함된 가격인가요?").is_empty());
        assert!(painted_text_rects(&price_question,"상품 가격과 택배비 계산 예시 보기").is_empty());
        click(&mut page,"어떻게 정하나요?");
        click(&mut page,"소매 가격표를 따릅니다.");
        let (price_basis,price_basis_geometry)=draw(&mut page,vec![]);
        assert_blocks(&price_basis_geometry,2);
        assert!(!painted_text_rects(&price_basis,"상품 가격표에 적힌 금액은").is_empty());
        assert!(!painted_text_rects(&price_basis,"부가세가 포함된 가격인가요?").is_empty());
        assert!(painted_text_rects(&price_basis,"어떻게 청구하나요?").is_empty());
        click(&mut page,"부가세가 포함된 가격인가요?");
        click(&mut page,"부가세가 포함된 가격입니다.");
        let (vat_basis,vat_basis_geometry)=draw(&mut page,vec![]);
        assert_blocks(&vat_basis_geometry,3);
        assert!(!painted_text_rects(&vat_basis,"거래처와 따로 정한 조건이 없으면 상품 가격은").is_empty());
        assert!(!painted_text_rects(&vat_basis,"어떻게 청구하나요?").is_empty());
        assert!(painted_text_rects(&vat_basis,"상품 가격과 택배비 계산 예시 보기").is_empty());
        click(&mut page,"어떻게 청구하나요?");
        click(&mut page,"가격표 금액 그대로 청구합니다.");
        let (freight_basis,freight_basis_geometry)=draw(&mut page,vec![]);
        assert_blocks(&freight_basis_geometry,4);
        assert!(!painted_text_rects(&freight_basis,"택배 운임표에 적힌 금액은").is_empty());
        assert!(painted_text_rects(&freight_basis,"택배비").is_empty());
        assert!(!painted_text_rects(&freight_basis,"부가세가 포함된 금액인가요?").is_empty());
        assert!(painted_text_rects(&freight_basis,"다음").is_empty());
        assert!(painted_text_rects(&freight_basis,"상품 가격과 택배비 계산 예시 보기").is_empty());
        click(&mut page,"부가세가 포함된 금액인가요?");
        click(&mut page,"부가세 별도 가격입니다.");
        let (freight_charge,_)=draw(&mut page,vec![]);
        assert!(!painted_text_rects(&freight_charge,"거래처와 따로 정한 조건이 없으면 택배비는").is_empty());
        click(&mut page,"어떻게 청구하나요?");
        click(&mut page,"운임표 금액 + 부가세 10%를 청구합니다.");
        let (free_shipping,_)=draw(&mut page,vec![]);
        assert!(painted_text_rects(&free_shipping,"입금 계좌").is_empty());
        assert!(painted_text_rects(&free_shipping,"다음").is_empty());
        click(&mut page,"상품 합계가 일정 금액 이상이면 택배비가 무료인가요?");
        click(&mut page,"상품 합계가 일정 금액 이상이면 택배비가 무료입니다.");
        for _ in 0..5{let _=draw(&mut page,vec![]);}
        let (amount_question,samples)=draw(&mut page,vec![]);
        assert!(painted_text_rects(&amount_question,"입금 계좌").is_empty());
        assert!(painted_text_rects(&amount_question,"다음").is_empty());
        let form=samples.iter().find_map(|sample|sample.form).unwrap();
        let pointer=form.inner.center();
        let locate=|samples:&[crate::ui_test_support::ComponentGeometry]|{
            samples.iter().find(|sample|sample.role=="free parcel minimum")
                .map(|sample|sample.rect.intersect(sample.clip))
                .filter(|visible|visible.width()>24.0&&visible.height()>12.0)
                .map(|visible|visible.center())
        };
        let mut pos=locate(&samples);
        for _ in 0..4{
            if pos.is_some(){break;}
            let _=draw(&mut page,vec![egui::Event::PointerMoved(pointer)]);
            let _=draw(&mut page,vec![egui::Event::MouseWheel{unit:egui::MouseWheelUnit::Point,
                delta:egui::vec2(0.0,-240.0),modifiers:egui::Modifiers::NONE}]);
            for _ in 0..8{let _=draw(&mut page,vec![]);}
            pos=locate(&draw(&mut page,vec![]).1);
        }
        let pos=pos.expect("minimum field in the form viewport");
        click_at(&mut page,pos);
        for digits in ["5","0000"]{
            let (typing,_)=draw(&mut page,vec![egui::Event::Text(digits.to_owned())]);
            assert!(painted_text_rects(&typing,"입금 계좌").is_empty(),"typing is not completion");
            assert!(painted_text_rects(&typing,"다음").is_empty());
            assert!(painted_text_rects(&typing,"상품 가격과 택배비 계산 예시 보기").is_empty());
        }
        assert_eq!(page.geometry_current_channel_state().1.unwrap().1["policy"]["freight"]["minimum"],50000);
        let _=draw(&mut page,vec![egui::Event::Key{key:egui::Key::Enter,physical_key:None,pressed:true,
            repeat:false,modifiers:egui::Modifiers::NONE}]);
        // Include the account control in this fixture and expose the last
        // controls just as a user would scroll the populated wizard.
        let (_,samples)=draw(&mut page,vec![]);
        let form=samples.iter().find(|s|s.role=="stable form viewport").unwrap();
        let pointer=egui::pos2(form.rect.left()+4.0,form.rect.top()+10.0);
        let _=draw(&mut page,vec![egui::Event::PointerMoved(pointer),
            egui::Event::MouseWheel{unit:egui::MouseWheelUnit::Point,
                delta:egui::vec2(0.0,-240.0),modifiers:egui::Modifiers::NONE}]);
        for _ in 0..6{let _=draw(&mut page,vec![]);}
        let (unanswered,_)=draw(&mut page,vec![]);
        assert!(!painted_text_rects(&unanswered,"입금 계좌").is_empty());
        assert!(painted_text_rects(&unanswered,"상품 가격과 택배비 계산 예시 보기").is_empty(),
            "the calculation example waits while the payment account is unanswered");
        click(&mut page,"어느 계좌로 받나요?");
        click(&mut page,"주문마다 정합니다.");
        assert_eq!(page.geometry_current_channel_state().1.unwrap().1["accountId"],"");
        let (priced,priced_geometry)=draw(&mut page,vec![]);
        let last_question=priced_geometry.iter().filter(|s|s.role=="editor interview question").last().unwrap();
        let example_button=painted_text_rects(&priced,"상품 가격과 택배비 계산 예시 보기")[0].0;
        let payment_next=painted_text_rects(&priced,"다음")[0].0;
        assert!((example_button.center().y-payment_next.center().y).abs()<=0.5);
        assert!(example_button.left()-last_question.rect.left()<24.0);
        assert!(last_question.rect.right()-payment_next.right()<24.0);
        assert!(example_button.top()>=last_question.rect.bottom());
        assert_eq!(painted_text_rects(&priced,"상품 가격과 택배비 계산 예시 보기").len(),1);
        click(&mut page,"상품 가격과 택배비 계산 예시 보기");
        let (payment_example,_)=draw(&mut page,vec![]);
        let next_fill=crate::theme::button_visual(crate::theme::ButtonRole::ActiveManagementTab,crate::theme::VisualState::Normal,false).1;
        let is_blue_next=|output:&egui::FullOutput|{
            fn has_fill(shape:&egui::Shape,wanted:egui::Color32,center:egui::Pos2)->bool{
                match shape{
                    egui::Shape::Rect(rect)=>rect.fill==wanted&&rect.rect.contains(center),
                    egui::Shape::Vec(children)=>children.iter().any(|shape|has_fill(shape,wanted,center)),
                    _=>false,
                }
            }
            painted_text_rects(output,"다음").iter().any(|(caption,_)|
                output.shapes.iter().any(|shape|has_fill(&shape.shape,next_fill,caption.center())))
        };
        assert!(is_blue_next(&answered)&&is_blue_next(&payment_example));
        for row in ["상품","운임","고객에게 청구하는 총 금액"]{
            assert!(!painted_text_rects(&payment_example,row).is_empty(),"missing combined example row: {row}");
        }
        for label in ["다음","적용","운임표 금액 + 부가세 10%를 청구합니다."]{
            assert_rect_geometry(label,painted_text_rects(&priced,label)[0].0,painted_text_rects(&payment_example,label)[0].0,0.5);
        }
        click(&mut page,"상품 가격과 택배비 계산 예시 보기");
        let (closed,_)=draw(&mut page,vec![]);
        assert!(painted_text_rects(&closed,"거래 방식").is_empty(),"close the overlay before scrolling the form");
        let _=draw(&mut page,vec![egui::Event::PointerMoved(pointer),
            egui::Event::MouseWheel{unit:egui::MouseWheelUnit::Point,
                delta:egui::vec2(0.0,240.0),modifiers:egui::Modifiers::NONE}]);
        for _ in 0..6{let _=draw(&mut page,vec![]);}
        click(&mut page,"소매 가격표를 따릅니다.");
        click(&mut page,"주문마다 견적을 내서 정합니다.");
        assert_eq!(page.geometry_current_channel_state().1.unwrap().1["policy"]["pricing"],serde_json::json!("MANUAL_QUOTE"));
        let (price_answer,_)=draw(&mut page,vec![]);
        assert!(painted_text_rects(&price_answer,"어떻게 정하나요?").is_empty());
        assert!(!painted_text_rects(&price_answer,"주문마다 견적을 내서 정합니다.").is_empty());
        click(&mut page,"다음");
        assert_eq!(page.geometry_current_channel_state().1.unwrap().0,3);
        let (finish,_)=draw(&mut page,vec![]);
        for moved in ["택배비","운임표 금액 + 부가세 10%를 청구합니다.","무료배송 조건이 없습니다.","상품 가격과 택배비 계산 예시 보기"]{
            assert!(painted_text_rects(&finish,moved).is_empty(),"duplicate payment question: {moved}");
        }
        click(&mut page,"3  가격 및 결제");
        assert_eq!(page.geometry_current_channel_state().1.unwrap().0,2);
        click(&mut page,"1  주문 접수");
        assert_eq!(page.geometry_current_channel_state().1.unwrap().0,0);
        assert_eq!(page.geometry_current_channel_state().1.unwrap().1["registrationMethods"],serde_json::json!(["file"]));
        click(&mut page,"취소");
        click(&mut page,"적용하지 않고 닫기");
        assert!(page.geometry_current_channel_state().1.is_none());
        assert_eq!(page.geometry_current_channel_state().0,&original);

        page.geometry_open_current_channel(true);
        for _ in 0..4{let _=draw(&mut page,vec![]);}
        let draft=page.geometry_current_channel_state().1.unwrap().1.clone();
        let (_,geometry)=draw(&mut page,vec![]);
        let form=geometry.iter().find(|sample|sample.role=="stable form viewport").and_then(|s|s.form).unwrap().outer;
        for (tab,label,expected) in [(1,"다음",heading),(2,"다음","상품 가격은"),(3,"다음","고객에게 보낼 메시지에 어떤 이름을 넣을까요?")]{
            click(&mut page,label);
            let (output,geometry)=draw(&mut page,vec![]);
            assert_eq!(page.geometry_current_channel_state().1.unwrap().0,tab);
            assert_eq!(page.geometry_current_channel_state().1.unwrap().1,&draft,"tab navigation is read-only");
            let after=geometry.iter().find(|sample|sample.role=="stable form viewport").and_then(|s|s.form).unwrap().outer;
            assert_rect_geometry("interview tab retains modal slot",form,after,0.5);
            assert_blocks(&geometry,geometry.iter().filter(|s|s.role=="editor interview question").count());
            assert!(!painted_text_rects(&output,expected).is_empty());
            if tab==2 {
                assert!(painted_text_rects(&output,"택배 운임표에 적힌 금액은").is_empty(),"a direct handover origin does not ask about parcel even if another origin supports it");
            }
            for removed in ["연결 사업자","접수창 표시","기본 송하인"]{
                assert!(painted_text_rects(&output,removed).is_empty(),"removed question: {removed}");
            }
        }
        let (blank_name,blank_geometry)=draw(&mut page,vec![]);
        assert!(painted_text_rects(&blank_name,"이 판매 경로의 이름은").is_empty());
        assert!(painted_text_rects(&blank_name,"이 이름 쓰기").is_empty());
        click(&mut page,"적용");
        assert!(page.geometry_current_channel_state().1.is_some(),"hidden name step cannot be skipped");
        click(&mut page,"예: 별무리상사");
        let (entered,entered_geometry)=draw(&mut page,vec![egui::Event::Text("별무리상사".into())]);
        assert!(!painted_text_rects(&entered,"이 판매 경로의 이름은").is_empty());
        assert!(painted_text_rects(&entered,"이 이름 쓰기").is_empty());
        assert_eq!(entered_geometry.iter().filter(|s|s.role=="editor interview question").count(),
            blank_geometry.iter().filter(|s|s.role=="editor interview question").count()+1);
        click(&mut page,"적용");
        let (rows,modal)=page.geometry_current_channel_state();
        assert!(modal.is_none(),"ready businessless route should apply");
        let row=rows.as_array().unwrap().last().unwrap();
        assert_eq!(row["active"],true);
        assert_eq!(row["customerDisplayName"],"별무리상사");
        assert_eq!(row["showInReception"],true);
        assert_eq!(row["registrationMethods"],serde_json::json!(["direct"]));
        assert!(row.get("businessId").is_none());
        assert_eq!(row["policy"]["vat"]["lineRules"]["chargeByTradeMode"],true);
        assert!(row["id"].as_str().is_some_and(|id|!id.is_empty()));
        let saved=rows.clone();
        page.geometry_reopen_last_current_channel();
        for _ in 0..4{let _=draw(&mut page,vec![]);}
        let (edited,edit_geometry)=draw(&mut page,vec![]);
        let edit_form=edit_geometry.iter().find(|sample|sample.role=="stable form viewport").and_then(|s|s.form).unwrap().outer;
        assert_rect_geometry("registration and editing share the same modal size",form,edit_form,0.5);
        let tab_rect=|samples:&[crate::ui_test_support::ComponentGeometry]|samples.iter()
            .find(|sample|sample.role=="modal navigation tabs").unwrap().rect;
        assert_rect_geometry("registration and editing share the same tabs",first_tab,tab_rect(&edit_geometry),0.5);
        for label in ["이 판매 경로에서는","취소","적용","닫기"]{
            let rect=|output:&egui::FullOutput|painted_text_rects(output,label).first()
                .unwrap_or_else(||panic!("missing shared anchor: {label}")).0;
            assert_rect_geometry(label,rect(&initial),rect(&edited),0.5);
        }
        for removed in ["상세 관리","일시 중지","삭제","접수창에서 숨기기","접수창에 표시"]{
            assert!(painted_text_rects(&edited,removed).is_empty(),"removed editor action: {removed}");
        }
        assert_eq!(page.geometry_current_channel_state().1.unwrap().1["showInReception"],true);
        click(&mut page,"4  이름 설정");
        assert_eq!(page.geometry_current_channel_state().1.unwrap().0,3);
        click(&mut page,"1  주문 접수");
        assert_eq!(page.geometry_current_channel_state().1.unwrap().1["registrationMethods"],serde_json::json!(["direct"]));
        click(&mut page,"취소");
        assert_eq!(page.geometry_current_channel_state().0,&saved);
    }

    #[test]
    fn actual_channel_row_menu_is_separate_and_delete_requires_confirmation(){
        use crate::ui_test_support::{begin_component_geometry,finish_component_geometry,painted_text_rects};
        let ctx=test_context();
        let screen=Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(1920.0,1080.0));
        let gateway:Arc<dyn BandoGateway>=Arc::new(GeometryGateway);
        let mut page=crate::settings_view::SettingsView::geometry_registry_fixture(Arc::clone(&gateway),ctx.clone(),4,2,false);
        let draw=|page:&mut crate::settings_view::SettingsView,events:Vec<egui::Event>|{
            begin_component_geometry();
            let output=ctx.run(egui::RawInput{screen_rect:Some(screen),time:Some(ctx.input(|i|i.time)+0.05),
                predicted_dt:0.05,events,..Default::default()},|ctx|{
                egui::CentralPanel::default().show(ctx,|ui|{page.show_page(ui,Arc::clone(&gateway));});
                page.geometry_draw_scroll_form(ctx,screen.shrink(12.0),Arc::clone(&gateway));
            });
            (output,finish_component_geometry(screen))
        };
        let click=|page:&mut crate::settings_view::SettingsView,pos:egui::Pos2|{
            let _=draw(page,vec![egui::Event::PointerMoved(pos)]);
            for pressed in [true,false]{
                let _=draw(page,vec![egui::Event::PointerButton{pos,button:egui::PointerButton::Primary,
                    pressed,modifiers:egui::Modifiers::NONE}]);
            }
        };
        let painted=|output:&egui::FullOutput,label:&str|{
            painted_text_rects(output,label).into_iter().find(|(rect,clip)|clip.contains_rect(*rect))
                .unwrap_or_else(||panic!("missing visible action {label}")).0.center()
        };
        let open_menu=|page:&mut crate::settings_view::SettingsView|{
            let (output,geometry)=draw(page,vec![]);
            let menu=geometry.iter().find(|sample|sample.role=="channel row menu").unwrap();
            let edit=geometry.iter().find(|sample|sample.role=="registry row").unwrap();
            let cells=geometry.iter().filter(|sample|sample.role=="registry detail cell"
                &&sample.rect.center().y==edit.rect.center().y).collect::<Vec<_>>();
            assert_eq!(cells.len(),5,"four data columns and one separate management column");
            assert!(cells[3].rect.right()<=cells[4].rect.left());
            assert!(cells[4].rect.contains_rect(menu.rect),"button must sit wholly inside its own column");
            assert!((cells[4].rect.center().x-menu.rect.center().x).abs()<=0.5/output.pixels_per_point
                &&(cells[4].rect.center().y-menu.rect.center().y).abs()<=0.5/output.pixels_per_point,
                "management button {:?} must center in action cell {:?}",menu.rect,cells[4].rect);
            assert!(edit.rect.right()<=cells[4].rect.left(),"management cell is not part of the edit target");
            assert!(menu.rect.contains(painted(&output,"관리")));
            click(page,menu.rect.center());
            assert!(!page.has_channel_modal(),"menu must not open the editor");
            draw(page,vec![]).0
        };
        for _ in 0..4{let _=draw(&mut page,vec![]);}
        let original=page.geometry_current_channel_state().0.clone();
        let output=open_menu(&mut page);
        click(&mut page,painted(&output,"일시 중지"));
        assert_eq!(page.geometry_current_channel_state().0[0]["active"],false);
        assert_eq!(page.geometry_current_channel_state().0[1],original[1]);
        let output=open_menu(&mut page);
        click(&mut page,painted(&output,"사용 재개"));
        assert_eq!(page.geometry_current_channel_state().0,&original);
        let output=open_menu(&mut page);
        click(&mut page,painted(&output,"삭제"));
        assert!(page.has_channel_modal());
        assert_eq!(page.geometry_current_channel_state().0,&original);
        for _ in 0..3{let _=draw(&mut page,vec![]);}
        let (confirmation,_)=draw(&mut page,vec![]);
        assert!(!painted_text_rects(&confirmation,"판매 경로 삭제").is_empty());
        click(&mut page,painted(&confirmation,"취소"));
        assert!(!page.has_channel_modal());
        assert_eq!(page.geometry_current_channel_state().0,&original);

        let output=open_menu(&mut page);
        click(&mut page,painted(&output,"삭제"));
        for _ in 0..3{let _=draw(&mut page,vec![]);}
        let (confirmation,_)=draw(&mut page,vec![]);
        click(&mut page,painted(&confirmation,"삭제"));
        assert!(!page.has_channel_modal());
        assert_eq!(page.geometry_current_channel_state().0,&serde_json::json!([original[1].clone()]));
    }

    #[test]
    fn actual_settings_scroll_forms_reserve_rail_space(){
        use crate::ui_test_support::{begin_component_geometry,finish_component_geometry,assert_form_controls,assert_rect_geometry};
        for (kind,min_inputs,min_dropdowns) in [(0,9,2),(1,2,0),(2,7,0),(3,0,1),(4,3,0),(5,0,1),(6,7,0),(7,6,2)]{
            for (width,height,scale) in [(1000.0,950.0,1.0),(620.0,650.0,1.25),(1000.0,550.0,1.5)]
                .into_iter().chain(matches!(kind,0|1).then_some((420.0,550.0,1.0)))
                .chain((kind==1).then_some((420.0,950.0,1.0))){
                let ctx=test_context();
                let gateway:Arc<dyn BandoGateway>=Arc::new(GeometryGateway);
                let mut page=crate::settings_view::SettingsView::geometry_registry_fixture(Arc::clone(&gateway),ctx.clone(),1,2,false);
                page.geometry_open_scroll_form(kind);
                let screen=Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(width,height));
                let area=screen.shrink(12.0);
                let mut target=None;
                let mut baseline:Vec<(&str,f32,f32)>=Vec::new();
                let mut reached=Vec::new();
                let mut footer=None;
                let mut reached_rules=Vec::new();
                let needs_status=matches!(kind,0|1|2|3|7);
                let mut reached_status=!needs_status;
                let mut rail_verified=kind!=0||height>650.0;
                for frame in 0..20{
                    let events=target.map_or_else(Vec::new,|pos|vec![
                        egui::Event::PointerMoved(pos),
                        egui::Event::MouseWheel{unit:egui::MouseWheelUnit::Point,
                            delta:egui::vec2(0.0,-120.0),modifiers:egui::Modifiers::NONE}
                    ]);
                    // Native monitor DPI keeps the requested logical workspace unchanged.
                    let mut raw=egui::RawInput{screen_rect:Some(screen),time:Some(frame as f64*0.05),
                        predicted_dt:0.05,events,..Default::default()};
                    raw.viewports.get_mut(&raw.viewport_id).expect("test viewport")
                        .native_pixels_per_point=Some(scale);
                    let _output=ctx.run(raw,|ctx|{
                        assert_eq!(ctx.input(|i|i.content_rect()),screen,"settings form test screen");
                        assert_eq!(ctx.pixels_per_point(),scale,"settings form test DPI");
                        begin_component_geometry();
                        egui::CentralPanel::default().show(ctx,|_|{});
                        page.geometry_draw_scroll_form(ctx,area,Arc::clone(&gateway));
                    });
                    let samples=finish_component_geometry(screen);
                    if frame<2{continue;}
                    let forms=samples.iter().filter(|s|s.role=="stable form viewport").collect::<Vec<_>>();
                    assert_eq!(forms.len(),1,"settings form {kind} did not reach the common viewport");
                    let form=forms[0].form.expect("native form bounds");
                    if matches!(kind,1|3|5)&&frame>=7{
                        let rail_width=form.outer.right()-form.inner.right();
                        if height>=950.0{
                            assert!(rail_width.abs()<=1.0,
                                "maximum-content finite form must not scroll when the work area fits: {width}/{height}, rail {rail_width}");
                            if matches!(kind,1|3){
                                let status=samples.iter().find(|s|s.role=="settings editor status").expect("reserved status");
                                assert!(form.inner.expand(0.5).contains_rect(status.rect),
                                    "all editor content, including the maximum status reservation, must fit");
                            }
                        }else if height==550.0&&kind!=5{
                            assert!((rail_width-18.0).abs()<=1.0,
                                "short work area must retain the native overflow rail");
                        }
                    }
                    let header=samples.iter().find(|s|s.role=="popup"&&s.rect.bottom()<=form.outer.top()+0.5)
                        .expect("native modal header").rect;
                    assert!((form.outer.left()-header.left()-12.0).abs()<=0.5
                        &&(form.outer.right()-header.right()-9.0).abs()<=0.5,
                        "edge form must reclaim the right inset and frame padding without moving chrome");
                    if kind==0&&frame==2{
                        let painted=crate::ui_test_support::painted_text_rects(&_output,"상호명");
                        let label=samples.iter().find(|s|s.role=="form label"&&painted.iter()
                            .any(|(r,_)|s.rect.expand(0.5).contains_rect(*r))).expect("business name label");
                        assert!(painted.iter().any(|(r,clip)|label.rect.expand(0.5).contains_rect(*r)
                            &&clip.expand(0.5).contains_rect(*r)&&(r.right()-label.rect.right()).abs()<=0.5),
                            "native fitting label must be right aligned");
                        assert!(samples.iter().any(|s|s.role=="input"&&s.form.is_some()
                            &&(s.rect.center().y-label.rect.center().y).abs()<=0.5
                            &&(s.rect.left()-label.rect.right()-24.0).abs()<=0.5),
                            "native name input must start 24pt after its label");
                    }
                    // Diagnose the original overflowing native control before
                    // its geometry can cause a secondary section-rule failure.
                    crate::ui_test_support::assert_rect_inside("settings form outer",form.outer,screen,0.5);
                    assert!(assert_form_controls(&samples,0.5)>0,"settings form {kind} has no reachable controls");
                    // Interview rows use sentence alignment, not the form grid.
                    if kind!=3{
                        let labels=samples.iter().filter(|s|s.form.is_some()&&s.role=="form label").collect::<Vec<_>>();
                        assert!(!labels.is_empty(),"editor must render grid-owned labels");
                        let first=labels[0].rect;
                        for label in &labels{
                            assert!((label.rect.left()-first.left()).abs()<=0.5
                                &&(label.rect.right()-first.right()).abs()<=0.5,
                                "settings editor {kind}: all sections must share one native label column: {:?} {:?}",first,label.rect);
                        }
                        // The exact font-measured width and stable star gutter are
                        // covered by measured_form_geometry_tests. Here check that
                        // native labels and controls stay aligned in the live forms.
                        assert!(first.width()>0.0,"editor must reserve space for its labels");
                        for input in samples.iter().filter(|s|s.form.is_some()&&matches!(s.role,"input"|"dropdown")){
                            // Adjacent controls may follow the leading field; no control may
                            // start to the left of the shared value column.
                            assert!(input.rect.left()>=first.right()+24.0-0.5,
                                "native editor control precedes shared value column");
                        }
                    }
                    if kind==1{
                        assert_eq!(samples.iter().filter(|s|s.form.is_some()&&s.role=="form label").count(),8,
                            "dispatch fields including base address and detail address must use the traced common form owner");
                    }
                    let groups=samples.iter().filter(|s|matches!(s.role,"editor section group"|"editor interview question")).collect::<Vec<_>>();
                    let interview_groups=groups.iter().filter(|s|s.role=="editor interview question").count();
                    let rules=samples.iter().filter(|s|s.role=="editor section boundary").collect::<Vec<_>>();
                    let stacks=samples.iter().filter(|s|s.role=="editor section stack").collect::<Vec<_>>();
                    // The existing direct-order route renders transaction, intake kind,
                    // contact sources and registration as four separate question panels.
                    // Its management actions live only in the registry row menu.
                    let expected:usize=match kind{0|7|2|3=>4,4|5=>3,1=>2,6=>6,_=>0};
                    let statuses=samples.iter().filter(|s|s.role=="settings editor status").collect::<Vec<_>>();
                    assert_eq!(statuses.len(),if needs_status{1}else{0},"settings form {kind}: status owner");
                    assert_eq!(groups.len(),expected,"settings form {kind}: section groups");
                    let accents=samples.iter().filter(|s|s.role=="section title accent").collect::<Vec<_>>();
                    let titles=samples.iter().filter(|s|s.role=="section title text").collect::<Vec<_>>();
                    assert_eq!(interview_groups,if kind==3{4}else{0},"interview uses independent questions");
                    if kind==3{
                        assert!(groups.iter().all(|question|question.role=="editor interview question"),
                            "route management must not occupy a section in the editor");
                        assert!(groups.windows(2).all(|pair|pair[0].rect.bottom()<=pair[1].rect.top()+0.5),
                            "route editor panels must not overlap");
                    }
                    assert_eq!(accents.len(),expected-interview_groups,"one accent per non-interview section");
                    assert_eq!(titles.len(),expected-interview_groups,"one title per non-interview section");
                    for (accent,title) in accents.iter().zip(&titles){
                        // All titles belong to peer groups on the same stack.
                        let group=groups.iter().find(|g|g.rect.expand(0.5).contains_rect(accent.rect)
                            &&(g.rect.top()-accent.rect.top()).abs()<=1.0)
                            .expect("native title must begin its owning group");
                        assert!((accent.rect.width()-3.0).abs()<=0.5
                            &&(accent.rect.height()-23.0).abs()<=0.5
                            &&(accent.rect.left()-group.rect.left()).abs()<=0.5
                            &&(title.rect.left()-accent.rect.right()-10.0).abs()<=0.5
                            &&(title.rect.center().y-accent.rect.center().y).abs()<=1.0
                            &&group.rect.expand(0.5).contains_rect(title.rect),
                            "section title geometry {kind}/{width}/{scale}: {:?} {:?}",accent.rect,title.rect);
                    }
                    let expected_stacks=if expected>0{1}else{0};
                    assert_eq!(rules.len(),expected.saturating_sub(expected_stacks+interview_groups.saturating_sub(1)),"settings form {kind}: section boundaries");
                    assert_eq!(stacks.len(),expected_stacks,"settings form {kind}: section owner");
                    if kind==6{
                        assert_eq!(groups.len(),6,"sender transfer uses six peer sections");
                        assert_eq!(rules.len(),5,"sender transfer uses one boundary between each peer");
                        for pair in groups.windows(2){
                            assert!(pair[0].rect.bottom()<=pair[1].rect.top()+0.5,
                                "sender transfer section groups must never contain each other");
                        }
                    }
                    if reached_rules.is_empty(){reached_rules=vec![false;rules.len()];}
                    if let Some(stack)=stacks.last(){
                        let near=|a:f32,b:f32|(a-b).abs()<=1.0;
                        let right=(form.outer.right()-30.0).min(form.inner.right()-12.0);
                        // The real business editor, including optional sections, must
                        // paint a native rail with the approved clearance at settled scroll.
                        if !rail_verified&&(form.outer.right()-form.inner.right()-18.0).abs()<=0.5{
                            fn collect_form_rails(shape:&egui::Shape,clip:Rect,inner:Rect,outer:Rect,out:&mut Vec<Rect>){
                                match shape{
                                    egui::Shape::Rect(r) if (r.rect.width()-10.0).abs()<=1.0
                                        &&r.rect.height()>=40.0&&r.rect.left()>=inner.right()-0.5
                                        &&r.rect.right()<=outer.right()+0.5
                                        &&r.rect.intersect(clip).intersect(outer).is_positive()=>out.push(r.rect),
                                    egui::Shape::Vec(shapes)=>for s in shapes{collect_form_rails(s,clip,inner,outer,out);},
                                    _=>{},
                                }
                            }
                            let mut rails=Vec::new();
                            for shape in &_output.shapes{
                                collect_form_rails(&shape.shape,shape.clip_rect,form.inner,form.outer,&mut rails);
                            }
                            for rail in &rails{
                                assert!(rail.left()-stack.rect.right()>=16.0-0.5
                                    &&(rail.right()-header.right()-5.0).abs()<=0.5
                                    &&(form.outer.right()-rail.right()-4.0).abs()<=0.5,
                                    "native edge rail must preserve clearance and chrome grid: {rail:?} {:?}",stack.rect);
                            }
                            rail_verified=!rails.is_empty();
                        }
                        assert!(near(stack.rect.left(),form.inner.left())&&near(stack.rect.right(),right),
                            "settings form {kind}, width {width}, scale {scale}: stack {:?} disagrees with independent rail {right}",stack.rect);
                        if let Some(status)=statuses.first(){
                            assert!(near(status.rect.left(),form.inner.left())&&near(status.rect.right(),right)
                                &&near(status.rect.height(),24.0),
                                "settings form {kind}: actual status {:?} disagrees with independent form bounds {right}",status.rect);
                            if form.inner.expand(0.5).contains_rect(status.rect)&&status.clip.expand(0.5).contains_rect(status.rect){
                                reached_status=true;
                            }
                        }
                        for group in &groups{
                            assert!(near(group.rect.left(),stack.rect.left())&&near(group.rect.right(),stack.rect.right()),
                                "settings form {kind}, width {width}, scale {scale}: actual group {:?} grew beyond the section budget {:?}",group.rect,stack.rect);
                        }
                        fn collect_rules(shape:&egui::Shape,clip:Rect,stack:Rect,viewport:Rect,out:&mut Vec<(Rect,Rect)>){
                            match shape{
                                egui::Shape::Rect(r) if r.fill==theme::border_ink(theme::BorderRole::Divider)&&
                                    (r.rect.height()-theme::SOFT_DIVIDER_WIDTH).abs()<=0.5&&
                                    (r.rect.left()-stack.left()).abs()<=0.5&&(r.rect.right()-stack.right()).abs()<=0.5&&
                                    stack.expand(0.5).contains_rect(r.rect)&&
                                    r.rect.intersect(clip).intersect(viewport).is_positive()=>out.push((r.rect,clip)),
                                egui::Shape::Vec(shapes)=>for shape in shapes{collect_rules(shape,clip,stack,viewport,out);},
                                _=>{},
                            }
                        }
                        let mut painted_rules=Vec::new();
                        for shape in &_output.shapes{
                            collect_rules(&shape.shape,shape.clip_rect,stack.rect,form.inner,&mut painted_rules);
                        }
                        for (painted,_) in &painted_rules{
                            assert!(rules.iter().any(|rule|near(painted.top(),rule.rect.top())&&near(painted.bottom(),rule.rect.bottom())),
                                "settings form {kind}: unexpected full-width section rule {painted:?}");
                        }
                        for (i,rule) in rules.iter().enumerate(){
                            let clip=rule.clip;
                            let rule=rule.rect;
                            let before=groups.iter().find(|g|near(rule.top()-g.rect.bottom(),theme::SECTION_DIVIDER_GAP))
                                .expect("section boundary must follow its actual preceding group").rect;
                            let after=groups.iter().find(|g|near(g.rect.top()-rule.bottom(),theme::SECTION_DIVIDER_GAP))
                                .expect("section boundary must precede its actual following group").rect;
                            assert!(near(rule.top()-before.bottom(),theme::SECTION_DIVIDER_GAP)
                                &&near(after.top()-rule.bottom(),theme::SECTION_DIVIDER_GAP),
                                "settings form {kind}: section clearance {before:?} {rule:?} {after:?}");
                            assert!(near(rule.height(),theme::SOFT_DIVIDER_WIDTH)
                                &&near(rule.left(),stack.rect.left())&&near(rule.right(),stack.rect.right()),
                                "settings form {kind}: section boundary width/height {rule:?} {:?}",stack.rect);
                            assert!(near(rule.left(),form.inner.left())&&near(rule.right(),right),
                                "settings form {kind}: boundary disagrees with independent form rail {rule:?} {right}");
                            if form.inner.expand(0.5).contains_rect(rule){
                                assert!(clip.expand(0.5).contains_rect(rule),"settings form {kind}: clipped section boundary");
                                let painted=painted_rules.iter().filter(|(rect,clip)|
                                    (rect.top()-rule.top()).abs()<=0.5&&(rect.bottom()-rule.bottom()).abs()<=0.5&&
                                    (rect.left()-rule.left()).abs()<=0.5&&(rect.right()-rule.right()).abs()<=0.5&&
                                    clip.expand(0.5).contains_rect(rule)).count();
                                assert_eq!(painted,1,"settings form {kind}: missing or duplicate painted rule {rule:?}");
                                reached_rules[i]=true;
                            }
                        }
                    }
                    let controls=samples.iter().filter(|s|s.form.is_some()
                        &&(matches!(s.role,"input"|"dropdown"|"button")||(kind==1&&s.role=="checkbox"))).collect::<Vec<_>>();
                    assert!(controls.iter().filter(|s|s.role=="input").count()>=min_inputs,
                        "settings form {kind} has missing native inputs");
                    assert!(controls.iter().filter(|s|s.role=="dropdown").count()>=min_dropdowns,
                        "settings form {kind} has missing native selectors");
                    if kind==1{
                        let checks=controls.iter().filter(|s|s.role=="checkbox").collect::<Vec<_>>();
                        assert_eq!(checks.len(),5,"all capability checkboxes must belong to the scroll form");
                        for (i,a) in checks.iter().enumerate(){
                            for b in &checks[i+1..]{
                                let overlap=a.rect.intersect(b.rect);
                                assert!(overlap.width()<=0.5||overlap.height()<=0.5,
                                    "dispatch checkbox overlap: {:?} {:?}",a.rect,b.rect);
                            }
                        }
                        if width==420.0{
                            assert!(checks.windows(2).all(|pair|pair[0].rect.bottom()<=pair[1].rect.top()+0.5),
                                "narrow dispatch capabilities must be a vertical list");
                        }
                        let buttons=controls.iter().filter(|s|s.role=="button").collect::<Vec<_>>();
                        assert_eq!(buttons.len(),4,"one search and three detail commands");
                        let detail=&buttons[1..];
                        let value_left=controls.iter().find(|s|s.role=="input").expect("dispatch name input").rect.left();
                        for command in detail{
                            assert!((command.rect.left()-value_left).abs()<=0.5
                                &&(command.rect.width()-detail[0].rect.width()).abs()<=0.5,
                                "native detail commands must share the same width and label column");
                        }
                        for pair in detail.windows(2){
                            assert!(pair[0].rect.bottom()<=pair[1].rect.top()+0.5,"detail command rows overlap");
                        }
                        for (command,caption) in detail.iter().zip(["연결 정보 이전","일시 중지","삭제"]){
                            if form.inner.expand(0.5).contains_rect(command.rect)&&command.clip.expand(0.5).contains_rect(command.rect){
                                assert!(crate::ui_test_support::painted_text_rects(&_output,caption).iter()
                                    .any(|(rect,clip)|rect.is_positive()&&command.rect.expand(0.5).contains_rect(*rect)
                                        &&clip.expand(0.5).contains_rect(*rect)),
                                    "detail command must render its full caption inside the native bounds: {caption}");
                            }
                        }
                    }
                    assert!(!controls.is_empty(),"settings form {kind} did not render native controls");
                    // Locate the actual painted search caption, then verify the
                    // input and native button allocations rather than a width estimate.
                    if matches!(kind,0|1|7)&&frame==2&&(width==420.0||width==1000.0){
                        let caption=if kind==1{"주소 검색"}else{"조회"};
                        let painted=crate::ui_test_support::painted_text_rects(&_output,caption);
                        let index=controls.iter().position(|control|control.role=="button"&&
                            painted.iter().any(|(rect,clip)|rect.is_positive()&&clip.expand(0.5).contains_rect(*rect)
                                &&control.rect.expand(0.5).contains_rect(*rect)))
                            .expect("native input action button");
                        let input=controls.get(index.checked_sub(1).expect("address input before search"))
                            .expect("native input preceding action");
                        let button=controls[index];
                        assert_eq!(input.role,"input");
                        let inline=(input.rect.center().y-button.rect.center().y).abs()<=0.5;
                        if inline{
                            assert!(input.rect.width()>=60.0-0.5
                                &&button.rect.left()-input.rect.right()>=8.0-0.5,
                                "inline action must preserve the input minimum and inter-control gap");
                        }else{
                            assert!(width==420.0
                                &&(input.rect.left()-button.rect.left()).abs()<=0.5
                                &&input.rect.bottom()<=button.rect.top()+0.5,
                                "only a narrow action may stack, aligned to the value column");
                        }
                    }
                    if baseline.is_empty(){
                        baseline=controls.iter().map(|s|(s.role,s.rect.left(),s.rect.right())).collect();
                        reached=vec![false;controls.len()];
                    }
                    assert_eq!(controls.len(),baseline.len(),"settings form {kind} changed its control set while scrolling");
                    for (index,control) in controls.iter().enumerate(){
                        let (role,left,right)=baseline[index];
                        assert_eq!(control.role,role);
                        assert!((control.rect.left()-left).abs()<=0.5&&(control.rect.right()-right).abs()<=0.5,
                            "settings form {kind}: {role} changed horizontal geometry during scroll");
                        if form.inner.expand(0.5).contains_rect(control.rect)
                            &&control.clip.expand(0.5).contains_rect(control.rect){
                            reached[index]=true;
                        }
                    }
                    let current_footer=samples.iter().rev().find(|s|s.role=="popup")
                        .expect("fixed modal footer").rect;
                    assert!((current_footer.left()-header.left()).abs()<=0.5
                        &&(current_footer.right()-header.right()).abs()<=0.5,"modal footer must keep the header grid");
                    if let Some(old)=footer{assert_rect_geometry("fixed form footer",current_footer,old,0.5);}
                    else{footer=Some(current_footer);}
                    if reached.iter().all(|v|*v)&&reached_rules.iter().all(|v|*v)&&reached_status&&rail_verified
                        &&(!matches!(kind,1|3|5)||frame>=7){break;}
                    // Drive the real outer native scrollbar; keep the pointer
                    // near the top-left, away from the nested sender list.
                    target=Some(egui::pos2(form.inner.left()+4.0,form.inner.top()+10.0));
                }
                assert!(!reached.is_empty()&&reached.iter().all(|v|*v),
                    "settings form {kind}: some real inputs/actions cannot be reached by scrolling");
                assert!(reached_rules.iter().all(|v|*v),"settings form {kind}: some section boundaries cannot be reached");
                assert!(reached_status,"settings form {kind}: reserved validation status cannot be reached");
                assert!(rail_verified,"overflowing business form did not verify native edge rail paint");
            }
        }
    }

    #[test]
    fn actual_dispatch_fulfillment_modal_click_apply_cancel_and_legacy_restore(){
        use crate::ui_test_support::{begin_component_geometry,finish_component_geometry,painted_text_rects};
        let ctx=test_context();
        let gateway:Arc<dyn BandoGateway>=Arc::new(GeometryGateway);
        let mut page=crate::settings_view::SettingsView::geometry_dispatch_fulfillment_fixture(Arc::clone(&gateway),ctx.clone());
        let screen=Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(1000.0,950.0));
        let area=screen.shrink(12.0);
        let draw=|page:&mut crate::settings_view::SettingsView,events:Vec<egui::Event>|{
            let output=ctx.run(egui::RawInput{screen_rect:Some(screen),time:Some(ctx.input(|i|i.time)+0.05),
                predicted_dt:0.05,events,..Default::default()},|ctx|{
                begin_component_geometry();
                egui::CentralPanel::default().show(ctx,|_|{});
                page.geometry_draw_scroll_form(ctx,area,Arc::clone(&gateway));
            });
            (output,finish_component_geometry(screen))
        };
        let click=|page:&mut crate::settings_view::SettingsView,label:&str|{
            let (mut output,mut samples)=draw(page,vec![]);
            let locate=|output:&egui::FullOutput|painted_text_rects(output,label).into_iter()
                .find(|(rect,clip)|rect.is_positive()&&clip.expand(0.5).contains_rect(*rect))
                .map(|(rect,_)|rect.center());
            let mut pos=locate(&output);
            for direction in [-1.0,1.0]{
                for _ in 0..6{
                    if pos.is_some(){break;}
                    let form=samples.iter().find(|s|s.role=="stable form viewport").expect("native scroll form");
                    let pointer=egui::pos2(form.rect.left()+4.0,form.rect.top()+10.0);
                    (output,samples)=draw(page,vec![egui::Event::PointerMoved(pointer),
                        egui::Event::MouseWheel{unit:egui::MouseWheelUnit::Point,
                            delta:egui::vec2(0.0,120.0*direction),modifiers:egui::Modifiers::NONE}]);
                    pos=locate(&output);
                }
            }
            let pos=pos.unwrap_or_else(||panic!("unreachable native control: {label}"));
            let _=draw(page,vec![egui::Event::PointerMoved(pos)]);
            for pressed in [true,false]{
                let _=draw(page,vec![egui::Event::PointerButton{pos,button:egui::PointerButton::Primary,
                    pressed,modifiers:egui::Modifiers::NONE}]);
            }
        };
        let open=|page:&mut crate::settings_view::SettingsView|{
            page.geometry_open_scroll_form(1);
            for _ in 0..3{let _=draw(page,vec![]);}
        };
        open(&mut page);
        click(&mut page,"택배");
        click(&mut page,"택배");
        assert!(page.geometry_dispatch_fulfillment_state().1.unwrap().get("fulfillmentMethods").is_none());
        click(&mut page,"적용");
        assert!(page.geometry_dispatch_fulfillment_state().1.is_none());
        assert!(page.geometry_dispatch_fulfillment_state().0.get("fulfillmentMethods").is_none());
        open(&mut page);
        click(&mut page,"택배");click(&mut page,"직접 인계");click(&mut page,"취소");
        assert!(page.geometry_dispatch_fulfillment_state().1.is_none());
        assert!(page.geometry_dispatch_fulfillment_state().0.get("fulfillmentMethods").is_none());
        open(&mut page);
        click(&mut page,"택배");click(&mut page,"직접 인계");click(&mut page,"적용");
        assert_eq!(page.geometry_dispatch_fulfillment_state().0["fulfillmentMethods"],serde_json::json!(["PARCEL","DIRECT_HANDOVER"]));
        assert!(page.geometry_dispatch_fulfillment_state().1.is_none());
        open(&mut page);
        click(&mut page,"택배");click(&mut page,"직접 인계");click(&mut page,"적용");
        assert_eq!(page.geometry_dispatch_fulfillment_state().1.unwrap()["fulfillmentMethods"],serde_json::json!([]));
        assert_eq!(page.geometry_dispatch_fulfillment_state().0["fulfillmentMethods"],serde_json::json!(["PARCEL","DIRECT_HANDOVER"]));
        click(&mut page,"취소");

        // Exercise the moved management commands through native painted buttons,
        // not by invoking a synthetic state transition or the storage engine.
        let mut page=crate::settings_view::SettingsView::geometry_dispatch_detail_fixture(Arc::clone(&gateway),ctx.clone());
        let open_detail=|page:&mut crate::settings_view::SettingsView,index|{
            page.geometry_open_dispatch_detail(index);
            for _ in 0..3{let _=draw(page,vec![]);}
        };
        let original=page.geometry_dispatch_detail_state().0.clone();
        open_detail(&mut page,0); // referenced location
        click(&mut page,"일시 중지");click(&mut page,"삭제");
        assert_eq!(page.geometry_dispatch_detail_state().0,&original);
        assert!(!page.geometry_dispatch_detail_state().2);
        click(&mut page,"연결 정보 이전");
        assert!(page.geometry_dispatch_detail_state().2,"transfer must enter its existing editor");
        assert_eq!(page.geometry_dispatch_detail_state().0,&original);
        // The transfer has its own native window and scroll identity. Let
        // its initial sizing pass resolve before locating a visible action.
        for _ in 0..3{let _=draw(&mut page,vec![]);}
        click(&mut page,"취소");
        assert!(!page.has_dispatch_modal(),"transfer cancellation must close the native modal");
        assert_eq!(page.geometry_dispatch_detail_state().0,&original);
        open_detail(&mut page,3); // protected STORE
        click(&mut page,"일시 중지");click(&mut page,"삭제");
        assert_eq!(page.geometry_dispatch_detail_state().0,&original);
        click(&mut page,"취소");
        open_detail(&mut page,2); // unused active location
        click(&mut page,"택배"); // un-applied edit
        click(&mut page,"일시 중지");click(&mut page,"삭제");click(&mut page,"연결 정보 이전");
        assert_eq!(page.geometry_dispatch_detail_state().0,&original);
        assert!(page.geometry_dispatch_detail_state().1.is_some());
        assert!(!page.geometry_dispatch_detail_state().2);
        click(&mut page,"취소");
        assert_eq!(page.geometry_dispatch_detail_state().0,&original);
        let detail_widths=|page:&mut crate::settings_view::SettingsView|{
            let (_,samples)=draw(page,vec![]);
            let buttons=samples.iter().filter(|s|s.form.is_some()&&s.role=="button").collect::<Vec<_>>();
            assert_eq!(buttons.len(),4);
            buttons[1..].iter().map(|button|(button.rect.left(),button.rect.width())).collect::<Vec<_>>()
        };
        open_detail(&mut page,2);
        let active_widths=detail_widths(&mut page);
        click(&mut page,"일시 중지");
        assert!(!page.has_dispatch_modal());
        let mut expected=original.clone();expected[2]["active"]=serde_json::json!(false);
        assert_eq!(page.geometry_dispatch_detail_state().0,&expected);
        // A different staged change must prevent a database-side transfer.
        open_detail(&mut page,0);click(&mut page,"연결 정보 이전");
        assert!(!page.geometry_dispatch_detail_state().2);
        assert_eq!(page.geometry_dispatch_detail_state().0,&expected);
        click(&mut page,"취소");
        open_detail(&mut page,2);
        let paused_widths=detail_widths(&mut page);
        for ((active_left,active_width),(paused_left,paused_width)) in active_widths.iter().zip(paused_widths.iter()){
            assert!((active_left-paused_left).abs()<=0.5&&(active_width-paused_width).abs()<=0.5,
                "toggle caption or enabled state changed native detail width");
        }
        click(&mut page,"사용 재개");
        assert!(!page.has_dispatch_modal());
        assert_eq!(page.geometry_dispatch_detail_state().0,&original);
        open_detail(&mut page,2);click(&mut page,"삭제");
        assert!(!page.has_dispatch_modal());
        expected=original.clone();expected.as_array_mut().unwrap().remove(2);
        assert_eq!(page.geometry_dispatch_detail_state().0,&expected,"only the chosen location may be removed from draft");
    }

    #[test]
    fn business_optional_section_click_and_error_reveal_keep_three_boundaries(){
        use crate::ui_test_support::{begin_component_geometry,finish_component_geometry,painted_text_rects};
        let ctx=test_context();
        let gateway:Arc<dyn BandoGateway>=Arc::new(GeometryGateway);
        let mut page=crate::settings_view::SettingsView::geometry_registry_fixture(Arc::clone(&gateway),ctx.clone(),1,2,false);
        page.geometry_open_scroll_form(7);
        let screen=Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(1400.0,1200.0));
        let area=screen.shrink(12.0);
        let draw=|page:&mut crate::settings_view::SettingsView,events:Vec<egui::Event>|{
            let output=ctx.run(egui::RawInput{screen_rect:Some(screen),time:Some(ctx.input(|i|i.time)+0.05),
                predicted_dt:0.05,events,..Default::default()},|ctx|{
                begin_component_geometry();
                egui::CentralPanel::default().show(ctx,|_|{});
                page.geometry_draw_scroll_form(ctx,area,Arc::clone(&gateway));
            });
            (output,finish_component_geometry(screen))
        };
        let check=|samples:&[crate::ui_test_support::ComponentGeometry],opened:bool|{
            assert_eq!(samples.iter().filter(|s|s.role=="editor section group").count(),4);
            assert_eq!(samples.iter().filter(|s|s.role=="editor section boundary").count(),3);
            let inputs=samples.iter().filter(|s|s.form.is_some()&&s.role=="input").count();
            assert_eq!(inputs,if opened{6+4}else{6},"base address, detail address, industry and category must actually render only when open");
        };
        for _ in 0..3{let _=draw(&mut page,vec![]);}
        let (mut output,mut samples)=draw(&mut page,vec![]);
        check(&samples,false);
        for opened in [true,false]{
            let pos=painted_text_rects(&output,"선택 정보").into_iter()
                .map(|(r,clip)|r.intersect(clip)).find(|r|r.is_positive()).expect("visible optional header").center();
            let _=draw(&mut page,vec![egui::Event::PointerMoved(pos)]);
            for pressed in [true,false]{
                let _=draw(&mut page,vec![egui::Event::PointerButton{pos,button:egui::PointerButton::Primary,
                    pressed,modifiers:egui::Modifiers::NONE}]);
            }
            for _ in 0..8{let _=draw(&mut page,vec![]);}
            (output,samples)=draw(&mut page,vec![]);
            check(&samples,opened);
        }
        page.geometry_reveal_business_optional_error(&ctx);
        for _ in 0..8{let _=draw(&mut page,vec![]);}
        let (_,samples)=draw(&mut page,vec![]);
        check(&samples,true);
    }

    #[test]
    fn actual_settings_card_headings_have_equal_clearance(){
        use crate::ui_test_support::{begin_component_geometry,finish_component_geometry};
        for (tab,card_count,action_count) in [(0,3,1),(1,1,1)]{
            for scale in [1.0,1.25,1.5]{
                let ctx=test_context();
                ctx.set_pixels_per_point(scale);
                let gateway:Arc<dyn BandoGateway>=Arc::new(GeometryGateway);
                let mut page=crate::settings_view::SettingsView::geometry_registry_fixture(
                    Arc::clone(&gateway),ctx.clone(),tab,2,false);
                let screen=Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(1920.0,1080.0));
                let mut samples=Vec::new();
                for _ in 0..3{
                    begin_component_geometry();
                    let _=ctx.run(egui::RawInput{screen_rect:Some(screen),..Default::default()},|ctx|{
                        egui::CentralPanel::default().show(ctx,|ui|{
                            page.show_page(ui,Arc::clone(&gateway));
                        });
                    });
                    samples=finish_component_geometry(screen);
                }
                let headers=samples.iter().filter(|s|s.role=="settings card header").collect::<Vec<_>>();
                let actions=samples.iter().filter(|s|s.role=="settings card header action").collect::<Vec<_>>();
                assert_eq!(headers.len(),card_count,"tab {tab}");
                assert_eq!(actions.len(),action_count,"tab {tab}");
                for header in headers{
                    let card=samples.iter().find(|s|s.role=="card"&&s.rect.contains_rect(header.rect)).unwrap();
                    let accent=samples.iter().find(|s|s.role=="section title accent"&&header.rect.contains_rect(s.rect)).unwrap();
                    let rule=samples.iter().find(|s|s.role=="settings card header rule"&&card.rect.contains_rect(s.rect)).unwrap();
                    let above=accent.rect.top()-card.rect.top();
                    let below=rule.rect.top()-accent.rect.bottom();
                    assert!((above-below).abs()<=1.0,"tab {tab} at {scale}: above {above}, below {below}");
                    if let Some(action)=actions.iter().find(|s|header.rect.contains_rect(s.rect)){
                        assert!((accent.rect.center().y-action.rect.center().y).abs()<=1.0);
                    }
                }
            }
        }
    }

    #[test]
    fn actual_settings_registry_actions_remain_complete(){
        use crate::ui_test_support::{begin_component_geometry,finish_component_geometry,assert_registry_actions};
        // Exercise all five real registry routes, not the old empty fixture.
        let mut registry_width:Option<f32>=None;
        for (tab,buttons,data_columns) in [(1,0,1),(2,2,3),(3,0,4),(4,0,4),(7,0,4)]{
            let mut heights=std::collections::BTreeMap::new();
            let cases=[(1400.0,2,1.0,false,0),(1400.0,10,1.0,false,0),
                (1400.0,11,1.0,false,0),(1400.0,2,1.5,true,2.min(data_columns-1)),
                (720.0,2,1.25,false,0),(1400.0,11,2.0,false,1),(1400.0,0,1.0,false,data_columns)];
            let extra=(1..=data_columns).filter(|_|buttons==0).map(|column|(1400.0,2,1.0,false,column));
            for (width,count,scale,read_only,column) in cases.into_iter().chain(extra){
                let ctx=test_context();ctx.set_pixels_per_point(scale);
                let gateway:Arc<dyn BandoGateway>=Arc::new(GeometryGateway);
                let mut page=crate::settings_view::SettingsView::geometry_registry_fixture(
                    Arc::clone(&gateway),ctx.clone(),tab,count,read_only);
                let screen=Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(1600.0,1000.0));
                let work=Rect::from_min_size(egui::pos2(16.0,16.0),egui::vec2(width,950.0));
                let original=(buttons==0).then(||page.geometry_detail_registry_state(tab).0.clone());
                let mut target=None;
                let mut wheel=false;
                let mut complete_rows=0;
                let mut baseline:Option<Vec<Rect>>=None;
                for frame in 0..16{
                    let events=target.map_or_else(||vec![egui::Event::PointerGone],|pos|{
                        let mut events=vec![egui::Event::PointerMoved(pos)];
                        if wheel{events.push(egui::Event::MouseWheel{unit:egui::MouseWheelUnit::Point,
                            delta:egui::vec2(-1500.0,0.0),modifiers:egui::Modifiers::NONE});}
                        if buttons==0&&frame>=14{events.push(egui::Event::PointerButton{pos,button:egui::PointerButton::Primary,
                            pressed:frame==14,modifiers:egui::Modifiers::NONE});}
                        events
                    });
                    let output=ctx.run(egui::RawInput{screen_rect:Some(screen),time:Some(frame as f64*0.1),
                        predicted_dt:0.1,events,..Default::default()},|ctx|{
                        begin_component_geometry();
                        egui::CentralPanel::default().show(ctx,|root|{
                            let mut host=root.new_child(egui::UiBuilder::new()
                                .id_salt("registry-clipping-page").max_rect(work).layout(Layout::top_down(Align::Min)));
                            host.set_clip_rect(work);host.set_width(work.width());
                            page.show_page(&mut host,Arc::clone(&gateway));
                        });
                    });
                    let samples=finish_component_geometry(screen);
                    let registry=samples.iter().filter(|s|s.registry.is_some()).collect::<Vec<_>>();
                    if frame<2{continue;}
                    let visible=assert_registry_actions(&output,&samples);
                    if tab==4&&frame==3{
                        let painted=|label|crate::ui_test_support::painted_text_rects(&output,label);
                        assert!(!painted("판매 경로 명칭").is_empty(),"sales route registry header must be visible");
                        assert!(painted("접수창").is_empty(),"sales route registry has no reception column");
                    }
                    let saves=samples.iter().filter(|s|s.role=="settings card save").collect::<Vec<_>>();
                    assert_eq!(saves.len(),usize::from(tab!=1),"only catalog groups save in their own editor");
                    let header=samples.iter().find(|s|s.role=="settings card header").expect("settings header");
                    let card=samples.iter().find(|s|s.role=="card"&&s.rect.contains_rect(header.rect))
                        .expect("registry header must be inside the card");
                    if let Some(save)=saves.first(){
                        assert!(card.rect.contains_rect(save.rect));
                        assert!((card.rect.right()-save.rect.right()-theme::SECTION_PADDING-theme::FRAME_STROKE_WIDTH).abs()<=1.0,
                            "save must align with card inner right");
                        assert!((card.rect.bottom()-save.rect.bottom()-theme::SECTION_PADDING-theme::FRAME_STROKE_WIDTH).abs()<=1.0,
                            "save must align with card inner bottom");
                        assert!((save.rect.height()-theme::ACTION_PRIMARY_HEIGHT).abs()<=0.5);
                    }
                    if tab==1&&frame==3{
                        let painted=|label|crate::ui_test_support::painted_text_rects(&output,label);
                        assert!(!painted("상품군 이름").is_empty(),"catalog registry must use a catalog column");
                        assert!(painted("사업자등록번호").is_empty(),"business data must not appear in catalog settings");
                    }
                    if frame==3{
                        let header=samples.iter().find(|s|s.role=="settings card header").expect("settings header");
                        let accent=samples.iter().find(|s|s.role=="section title accent").expect("shared title accent");
                        let title=samples.iter().find(|s|s.role=="section title text").expect("shared title text");
                        let badge=samples.iter().find(|s|s.role=="settings registered count").expect("registered count");
                        assert!((header.rect.height()-theme::ACTION_STANDARD_HEIGHT).abs()<=0.5);
                        assert!((accent.rect.width()-3.0).abs()<=0.5);
                        assert!((accent.rect.height()-23.0).abs()<=0.5);
                        assert!((title.rect.left()-accent.rect.right()-10.0).abs()<=1.0);
                        assert!(badge.rect.left()>=title.rect.right(),"count overlaps title");
                        assert!(header.rect.contains_rect(badge.rect),"count outside header");
                        let label=format!("{count}개");
                        assert!(crate::ui_test_support::painted_text_rects(&output,&label).iter()
                            .any(|(ink,clip)|header.rect.contains_rect(*ink)&&clip.contains_rect(*ink)),
                            "tab {tab}, count {count}: registered count must paint inside the header");
                    }
                    if width==1400.0&&scale==1.0&&!read_only&&frame==3{
                        if let Some(expected)=registry_width{
                            assert!((card.rect.width()-expected).abs()<=1.0,"registry card width differs by tab {tab}");
                        }else{registry_width=Some(card.rect.width());}
                        heights.insert(count,card.rect.height());
                        let viewport=samples.iter().find(|s|s.role=="reserved registry viewport")
                            .expect("actual reserved registry viewport");
                        assert!((viewport.rect.height()-10.0*theme::MANAGEMENT_COMPACT_ROW_HEIGHT).abs()<=1.0,
                            "tab {tab}, count {count}: ten-row viewport must remain reserved: {:?}",viewport.rect);
                    }
                    if buttons==0{
                        assert!(registry.is_empty(),"detail list must not render old row buttons");
                        let grid=samples.iter().filter(|s|s.role=="registry grid row").collect::<Vec<_>>();
                        let detail=samples.iter().filter(|s|s.role=="registry row").collect::<Vec<_>>();
                        assert_eq!(detail.len(),grid.len(),"one actual row target per rendered row");
                        if count==0{assert!(detail.is_empty());}
                        if count==2{assert_eq!(detail.len(),2);}
                        let cells=samples.iter().filter(|s|s.role=="registry detail cell").collect::<Vec<_>>();
                        let column_count=data_columns+usize::from(tab==4);
                        assert_eq!(cells.len(),detail.len()*column_count,"one rectangle for each native column");
                        for ((hit,row),row_cells) in detail.iter().zip(&grid).zip(cells.chunks_exact(column_count)){
                            let mut expected=row.rect;
                            if tab==4{
                                let action=row_cells[data_columns].rect;
                                expected.max.x=action.left();
                                assert_eq!(action.right(),row.rect.right(),"action column must end with the table");
                            }
                            crate::ui_test_support::assert_rect_geometry("registry data edit target",hit.rect,expected,0.5);
                            let native=hit.control_hit_rect().expect("native registry row response");
                            let visible=expected.intersect(row.clip);
                            if visible.is_positive(){
                                crate::ui_test_support::assert_rect_geometry("visible native registry row",native,visible,0.5);
                            }else{
                                assert!(!native.is_positive(),"offscreen registry row must not acquire a hit target");
                            }
                        }
                        complete_rows=detail.iter().filter(|hit|hit.rect.intersect(hit.clip).is_positive()).count();
                        for (cells,hit) in cells.chunks_exact(column_count).zip(&detail){
                            assert!((cells[0].rect.left()-hit.rect.left()).abs()<=0.5
                                &&cells[data_columns-1].rect.right()<=hit.rect.right()+0.5,
                                "the edit target spans every data cell, but not management controls");
                        }
                        if frame==12{
                            target=if column==data_columns{
                                Some(grid.last().map_or(card.rect.center(),|row|
                                    egui::pos2(row.rect.center().x,row.rect.bottom()+theme::SPACE_12)))
                            }else{
                                cells.get(column).and_then(|cell|{
                                    let visible=cell.rect.intersect(cell.clip);
                                    visible.is_positive().then(||visible.center())
                                })
                            };
                            assert!(target.is_some(),"target column {column} must be reachable");
                            if column==data_columns{assert!(detail.iter().all(|hit|!hit.rect.contains(target.unwrap())),
                                "blank-space case must not intersect a registered row");}
                        }
                        if frame==15{
                            let (draft,modal)=page.geometry_detail_registry_state(tab);
                            let should_open=!read_only&&column!=data_columns&&count>0;
                            assert_eq!(modal.is_some(),should_open,
                                "native row click at tab {tab}, column {column} must respect bounds and permission");
                            assert_eq!(Some(draft),original.as_ref(),"opening a detail must not change draft data");
                            if let Some(modal)=modal{assert_eq!(modal["id"],draft[0]["id"],"must open the clicked record");}
                        }
                        continue;
                    }
                    if count==0{assert!(registry.is_empty(),"empty registry rendered actions");continue;}
                    assert!(!registry.is_empty(),"populated settings tab {tab} did not render any native actions");
                    assert_eq!(registry.len()%buttons,0,"incomplete action group");
                    if count==2{assert_eq!(registry.len(),2*buttons,"missing row actions in tab {tab}");}
                    complete_rows=0;
                    for group in registry.chunks(buttons){
                        let row=group[0].registry.unwrap().row;
                        let expected=vec!["삭제","이전"];
                        assert_eq!(group.iter().map(|s|s.registry.unwrap().label).collect::<Vec<_>>(),expected);
                        assert!(group.iter().all(|s|s.registry.unwrap().row==row));
                        if visible.iter().filter(|&&index|index==row).count()==buttons{complete_rows+=1;}
                    }
                    let required=if count==2{2}else{1};
                    wheel=complete_rows<required;
                    target=if wheel{registry.iter().find_map(|s|{
                        let clip=s.registry.unwrap().viewport.intersect(screen);
                        clip.is_positive().then(||clip.center())
                    })}else if frame==14&&!read_only{
                        registry.iter().rev().find(|s|s.registry.unwrap().viewport.contains_rect(s.rect))
                            .map(|s|s.rect.center())
                    }else{None};
                    if frame==14&&!wheel{
                        baseline=Some(registry.iter().map(|s|s.rect).collect());
                    }else if frame==15&&!wheel{
                        if let Some(old)=baseline.as_ref(){
                            let now=registry.iter().map(|s|s.rect).collect::<Vec<_>>();
                            assert_eq!(now.len(),old.len());
                            for (a,b) in now.iter().zip(old){
                                crate::ui_test_support::assert_rect_geometry("registry hover",*a,*b,0.5);
                            }
                        }
                    }
                }
                if count>0{
                    let required=if count==2{2}else{1};
                    assert!(complete_rows>=required,"tab {tab}, width {width}, count {count}, scale {scale}: required action groups not fully reachable by scroll ({complete_rows}/{required})");
                }
            }
            let height=|count|*heights.get(&count).expect("real registry height sample");
            // The approved viewport budget is not driven by real row count.
            for count in [2,10,11]{
                assert!((height(count)-height(0)).abs()<=2.0,
                    "tab {tab}, count {count}: card must preserve the empty-list height");
            }
        }
        assert_dispatch_fulfillment_registry_content();
    }

    // Part of the existing mandatory native registry regression.
    fn assert_dispatch_fulfillment_registry_content(){
        use crate::ui_test_support::{begin_component_geometry,finish_component_geometry,painted_text_rects,
            assert_caption_visibility,assert_rect_geometry,ComponentGeometry};
        const FULL:&str="택배, 퀵 배송, 직접 인계, 화물, 기타";
        fn cells(samples:&[ComponentGeometry])->Vec<&ComponentGeometry>{
            let cells=samples.iter().filter(|s|s.role=="registry detail cell").collect::<Vec<_>>();
            assert_eq!(cells.len(),12,"three actual dispatch rows with four data columns");
            cells
        }
        fn inks(shape:&egui::Shape,label:&str,out:&mut Vec<egui::Color32>){
            match shape{
                egui::Shape::Text(text) if text.galley.text()==label=>{
                    for section in &text.galley.job.sections{
                        let ink=section.format.color;
                        out.push(text.override_text_color.unwrap_or(
                            if ink==egui::Color32::PLACEHOLDER{text.fallback_color}else{ink}));
                    }
                }
                egui::Shape::Vec(shapes)=>for shape in shapes{inks(shape,label,out);},
                _=>{}
            }
        }
        fn same_rect(a:Rect,b:Rect)->bool{
            (a.left()-b.left()).abs()<=0.5&&(a.top()-b.top()).abs()<=0.5
                &&(a.right()-b.right()).abs()<=0.5&&(a.bottom()-b.bottom()).abs()<=0.5
        }
        let mut exercised_overflow=false;
        for (width,scale) in [(1400.0,1.0),(720.0,1.25)]{
            let ctx=test_context();
            let gateway:Arc<dyn BandoGateway>=Arc::new(GeometryGateway);
            let mut page=crate::settings_view::SettingsView::geometry_dispatch_fulfillment_registry_fixture(
                Arc::clone(&gateway),ctx.clone());
            let original=page.geometry_dispatch_detail_state().0.clone();
            let screen=Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(1600.0,1000.0));
            let work=Rect::from_min_size(egui::pos2(16.0,16.0),egui::vec2(width,950.0));
            let mut draw=|events:Vec<egui::Event>|{
                let mut raw=egui::RawInput{screen_rect:Some(screen),time:Some(ctx.input(|i|i.time)+0.1),
                    predicted_dt:0.1,events,focused:true,..Default::default()};
                raw.viewports.get_mut(&raw.viewport_id).expect("dispatch viewport").native_pixels_per_point=Some(scale);
                let output=ctx.run(raw,|ctx|{
                    begin_component_geometry();
                    egui::CentralPanel::default().show(ctx,|root|{
                        let mut host=root.new_child(egui::UiBuilder::new()
                            .id_salt("fulfillment-registry-content").max_rect(work).layout(Layout::top_down(Align::Min)));
                        host.set_clip_rect(work);host.set_width(work.width());
                        page.show_page(&mut host,Arc::clone(&gateway));
                    });
                });
                (output,finish_component_geometry(screen))
            };
            for _ in 0..3{let _=draw(vec![]);}
            let (_,mut samples)=draw(vec![]);
            let before=cells(&samples)[3].rect.left();
            if width==720.0{
                let pointer=cells(&samples)[0].rect.intersect(cells(&samples)[0].clip).center();
                for frame in 0..12{
                    let mut events=Vec::new();
                    if frame==0{events.push(egui::Event::PointerMoved(pointer));}
                    if frame<3{events.push(egui::Event::MouseWheel{unit:egui::MouseWheelUnit::Point,
                        delta:egui::vec2(-1200.0,0.0),modifiers:egui::Modifiers::NONE});}
                    samples=draw(events).1;
                }
                assert!(cells(&samples)[3].rect.left()<before-0.5,"native horizontal scrolling must expose fulfillment");
            }
            let _=draw(vec![egui::Event::PointerGone]);
            for _ in 0..6{let _=draw(vec![]);}
            let (output,samples)=draw(vec![]);
            let data=cells(&samples);
            let mut captions=Vec::new();
            for (index,label) in [(3,FULL),(7,"택배"),(11,"미설정")]{
                let cell=data[index];
                assert!(cell.clip.expand(0.5).contains_rect(cell.rect),"fulfillment column must be reachable: {width}");
                // The common registry cell reserves an 8pt inset on both
                // sides. Identify the original paint by its effective clip,
                // not merely by a matching string anywhere on the screen.
                let content=cell.rect.shrink2(egui::vec2(theme::SPACE_8,0.0)).intersect(cell.clip);
                let paints=painted_text_rects(&output,label);
                assert_eq!(paints.len(),1,"only the original cell may paint {label} before hover");
                let (rect,clip)=paints[0];
                assert_rect_geometry("fulfillment caption clip",clip,content,0.5);
                assert!(rect.intersect(clip).is_positive(),"missing visible caption {label}");
                let overflow=rect.left()<content.left()-0.5||rect.right()>content.right()+0.5;
                if index!=3{assert!(!overflow,"short fulfillment caption must fit: {label}");}
                else{exercised_overflow|=overflow;}
                let visible=assert_caption_visibility(&output,label,content,overflow);
                assert_rect_geometry("original fulfillment caption",visible,rect,0.5);
                captions.push((index,label,rect,clip,overflow));
            }
            let mut colors=Vec::new();
            for shape in &output.shapes{inks(&shape.shape,FULL,&mut colors);}
            let muted=typography::management_table_cell_color_with_state(
                typography::ManagementTableCellRole::Muted,theme::TextState::Normal);
            assert!(!colors.is_empty()&&colors.iter().all(|ink|*ink==muted),"inactive fulfillment ink");
            // Hover fitting cells first, then the five-method row. Clear
            // hover between cases; no repeated motion may reset native timing.
            for &(index,label,cell_rect,cell_clip,overflow) in captions.iter().skip(1).chain(captions.iter().take(1)){
                let _=draw(vec![egui::Event::PointerGone]);
                for _ in 0..6{let _=draw(vec![]);}
                let pointer=data[index].rect.center();
                for frame in 0..=16{
                    let events=if frame==0{vec![egui::Event::PointerMoved(pointer)]}else{vec![]};
                    let (output,_)=draw(events);
                    let paints=painted_text_rects(&output,label);
                    let (original,additional):(Vec<_>,Vec<_>)=paints.into_iter().partition(|(rect,clip)|
                        same_rect(*rect,cell_rect)&&same_rect(*clip,cell_clip));
                    assert_eq!(original.len(),1,"missing or duplicate original cell caption {label}, frame={frame}");
                    assert!(additional.len()<=usize::from(overflow),
                        "unexpected or duplicate hover caption {label}, frame={frame}, width={width}");
                    if frame==16{
                        assert_eq!(additional.len(),usize::from(overflow),
                            "missing settled hover caption {label}, width={width}");
                        if let Some(&(rect,clip))=additional.first(){
                            assert!(rect.is_positive()&&screen.expand(0.5).contains_rect(rect)
                                &&clip.expand(0.5).contains_rect(rect),
                                "tooltip must render the full caption {label}");
                            // A second paint outside the original cell's
                            // content clip is attributable to this hover.
                            assert!(!same_rect(clip,cell_clip),"tooltip cannot reuse the clipped cell");
                            let visible=assert_caption_visibility(&output,label,rect,false);
                            assert_rect_geometry("visible fulfillment tooltip",visible,rect,0.5);
                        }else{
                            let visible=assert_caption_visibility(&output,label,cell_clip,false);
                            assert_rect_geometry("visible fitting fulfillment",visible,cell_rect,0.5);
                        }
                    }
                }
                // Keep the final hover active for the native click below.
            }
            let pointer=data[3].rect.center();
            for pressed in [true,false]{
                let _=draw(vec![egui::Event::PointerButton{pos:pointer,button:egui::PointerButton::Primary,
                    pressed,modifiers:egui::Modifiers::NONE}]);
            }
            drop(draw);
            assert_eq!(page.geometry_dispatch_detail_state().1,Some(&original[0]),
                "click on overflowing fulfillment cell must open the correct original row");
            assert_eq!(page.geometry_dispatch_detail_state().0,&original,"hover/click must not change settings");
        }
        assert!(exercised_overflow,"at least one real five-method cell must exercise the overflow tooltip");
    }

    #[test]
    fn actual_account_registry_input_highlights_match_cells(){
        use crate::ui_test_support::{begin_component_geometry,finish_component_geometry,
            registry_input_targets,assert_registry_input_highlights};
        // Exercise the real settings entry point with all three fields,
        // including the bank autocomplete path, at four native scales.
        for (width,scale,read_only) in [(1400.0,1.0,false),(1400.0,1.25,false),
            (1400.0,1.5,false),(1400.0,2.0,false),(720.0,1.25,false),(1400.0,1.0,true)]{
            let ctx=test_context();
            let gateway:Arc<dyn BandoGateway>=Arc::new(GeometryGateway);
            let mut page=crate::settings_view::SettingsView::geometry_registry_fixture(
                Arc::clone(&gateway),ctx.clone(),2,2,read_only);
            let screen=Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(1600.0,1000.0));
            let work=Rect::from_min_size(egui::pos2(16.0,16.0),egui::vec2(width,950.0));
            let mut draw=|events:Vec<egui::Event>|{
                let time=ctx.input(|i|i.time)+0.1;
                let mut raw=egui::RawInput{screen_rect:Some(screen),time:Some(time),
                    predicted_dt:0.1,events,..Default::default()};
                raw.viewports.get_mut(&raw.viewport_id).expect("account fixture viewport").native_pixels_per_point=Some(scale);
                let output=ctx.run(raw,|ctx|{
                    assert_eq!(ctx.input(|input|input.content_rect()),screen,"account fixture logical screen");
                    assert_eq!(ctx.pixels_per_point(),scale,"account fixture native DPI");
                    begin_component_geometry();
                    egui::CentralPanel::default().show(ctx,|root|{
                        let mut host=root.new_child(egui::UiBuilder::new()
                            .id_salt("account-highlight-page").max_rect(work).layout(Layout::top_down(Align::Min)));
                        host.set_clip_rect(work);host.set_width(work.width());
                        page.show_page(&mut host,Arc::clone(&gateway));
                    });
                });
                let samples=finish_component_geometry(screen);
                assert_eq!(samples.iter().filter(|s|s.role=="registry input cell").count(),6,
                    "two accounts must render all six editor slots");
                let targets=registry_input_targets(&samples,screen,&output);
                (output,targets)
            };
            for _ in 0..3{let _=draw(vec![egui::Event::PointerGone]);}
            let (output,baseline)=draw(vec![egui::Event::PointerGone]);
            assert_registry_input_highlights(&output,&baseline,&[]);
            // Compare actual painted text against row bounds at each scale.
            // Unlike the hover/focus outline checks, this catches baseline drift.
            fn text_shapes<'a>(shape:&'a egui::Shape,out:&mut Vec<&'a egui::epaint::TextShape>){
                match shape{
                    egui::Shape::Text(text)=>out.push(text),
                    egui::Shape::Vec(shapes)=>for child in shapes{text_shapes(child,out);},
                    _=>{},
                }
            }
            let mut painted=Vec::new();
            for clipped in &output.shapes{text_shapes(&clipped.shape,&mut painted);}
            for (cell,clip,_,_) in &baseline{
                if !clip.expand(0.5).contains_rect(*cell){continue;}
                let matching=painted.iter().copied().filter(|text|
                    !text.galley.text().is_empty()&&cell.contains(text.pos+egui::vec2(0.5,text.galley.size().y*0.5))
                ).collect::<Vec<_>>();
                assert_eq!(matching.len(),1,"each account cell must paint exactly one value");
                let value=matching[0];
                assert_eq!(value.galley.job.sections[0].format.line_height,Some(22.0));
                assert!((value.pos.y+value.galley.size().y*0.5-cell.center().y).abs()<=1.0/scale,
                    "account value must center like ordinary table text: scale={scale} value={:?} cell={cell:?}",value.pos);
            }
            let stable=|now:&[(Rect,Rect,egui::Id,bool)]|{
                assert_eq!(now.len(),baseline.len(),"registry editor count changed with state");
                for &(cell,clip,id,enabled) in &baseline{
                    let &(next,next_clip,_,next_enabled)=now.iter().find(|entry|entry.2==id)
                        .expect("registry editor disappeared or changed native identity");
                    assert_eq!(enabled,next_enabled);
                    crate::ui_test_support::assert_rect_geometry("registry state cell",next,cell,0.5);
                    crate::ui_test_support::assert_rect_geometry("registry state clip",next_clip,clip,0.5);
                }
            };
            let complete=baseline.iter().copied().filter(|(cell,clip,_,_)|
                clip.expand(0.5).contains_rect(*cell)).collect::<Vec<_>>();
            if width>=1400.0{assert_eq!(complete.len(),6,"all six account cells must be reachable");}
            else{assert!(!complete.is_empty(),"narrow registry must expose actual input cells");}
            for (cell,_,id,enabled) in complete{
                assert_eq!(enabled,!read_only,"unexpected account edit permission");
                // The former 3pt inset must no longer be a dead hit zone.
                let point=egui::pos2(cell.left()+1.5,cell.center().y);
                let _=draw(vec![egui::Event::PointerMoved(point)]);
                let (hover,targets)=draw(vec![egui::Event::PointerMoved(point)]);
                stable(&targets);
                assert_registry_input_highlights(&hover,&targets,if enabled{std::slice::from_ref(&id)}else{&[]});
                if enabled{
                    let _=draw(vec![egui::Event::PointerMoved(point),egui::Event::PointerButton{
                        pos:point,button:egui::PointerButton::Primary,pressed:true,modifiers:egui::Modifiers::NONE}]);
                    let _=draw(vec![egui::Event::PointerButton{
                        pos:point,button:egui::PointerButton::Primary,pressed:false,modifiers:egui::Modifiers::NONE}]);
                    let (focus,targets)=draw(vec![egui::Event::PointerGone]);
                    assert!(ctx.memory(|memory|memory.has_focus(id)),"native account editor focus not exercised");
                    stable(&targets);
                    assert_registry_input_highlights(&focus,&targets,&[id]);
                    // Use a real edit event on the holder field (rightmost
                    // data cell), not a separate synthetic paint helper.
                    let holder=baseline.iter().filter(|(r,_,_,_)|(r.center().y-cell.center().y).abs()<0.5)
                        .all(|(r,_,_,_)|r.right()<=cell.right()+0.5);
                    if width>=1400.0&&holder{
                        let &(other,_,other_id,_)=baseline.iter().find(|(r,_,other_id,_)|
                            *other_id!=id&&(r.center().y-cell.center().y).abs()<0.5)
                            .expect("second account input");
                        let _=draw(vec![egui::Event::PointerMoved(other.center())]);
                        let (both,targets)=draw(vec![egui::Event::PointerMoved(other.center())]);
                        assert!(ctx.memory(|memory|memory.has_focus(id)),"focus lost on another cell hover");
                        stable(&targets);
                        assert_registry_input_highlights(&both,&targets,&[id,other_id]);
                        let _=draw(vec![egui::Event::PointerGone]);
                        let select_all=egui::Event::Key{
                            key:egui::Key::A,physical_key:None,pressed:true,repeat:false,
                            modifiers:egui::Modifiers{ctrl:true,command:true,..Default::default()},
                        };
                        let (empty,_)=draw(vec![select_all,egui::Event::Key{
                            key:egui::Key::Backspace,physical_key:None,pressed:true,
                            repeat:false,modifiers:egui::Modifiers::NONE,
                        }]);
                        let star=crate::ui_test_support::painted_text_rects(&empty,"*");
                        assert_eq!(star.len(),1,"only the cleared account cell must show a star");
                        assert!(cell.contains(star[0].1.center()),"star belongs to its account row and column");
                        let short="QA Holder".to_owned();
                        let (filled,_)=draw(vec![egui::Event::Text(short.clone())]);
                        assert!(crate::ui_test_support::painted_text_rects(&filled,"*").is_empty(),
                            "the star must disappear when the cell is filled");
                        let title=crate::ui_test_support::painted_text_rects(&filled,"\u{C608}\u{AE08}\u{C8FC}");
                        let actual=crate::ui_test_support::painted_text_rects(&filled,&short);
                        assert_eq!((title.len(),actual.len()),(1,1));
                        assert!((title[0].0.left()-actual[0].0.left()).abs()<=1.0/scale,
                            "heading and input must share the same left anchor: {:?} {:?}",title[0],actual[0]);
                        let text="LongAccountHolder012345678901234567890123456789".to_owned();
                        let (edited,targets)=draw(vec![egui::Event::Key{
                            key:egui::Key::A,physical_key:None,pressed:true,repeat:false,
                            modifiers:egui::Modifiers{ctrl:true,command:true,..Default::default()},
                        },egui::Event::Text(text.clone())]);
                        assert!(!crate::ui_test_support::painted_text_rects(&edited,&text).is_empty(),
                            "long holder value was not rendered by native edit");
                        stable(&targets);
                        assert_registry_input_highlights(&edited,&targets,&[id]);
                    }
                    ctx.memory_mut(|memory|memory.surrender_focus(id));
                }
                let _=draw(vec![egui::Event::PointerGone]);
                let (idle,targets)=draw(vec![egui::Event::PointerGone]);
                stable(&targets);
                assert_registry_input_highlights(&idle,&targets,&[]);
            }
        }
    }
    #[test]
    fn actual_account_registry_highlights_follow_native_scroll_boundaries(){
        use crate::ui_test_support::{begin_component_geometry,finish_component_geometry,
            registry_input_targets,assert_registry_input_highlights};
        for (width,scale,count,read_only) in [(1400.0,1.0,11,false),(1400.0,2.0,100,false),
            (520.0,1.25,100,false),(520.0,1.5,11,true)]{
            let ctx=test_context();
            let gateway:Arc<dyn BandoGateway>=Arc::new(GeometryGateway);
            let mut page=crate::settings_view::SettingsView::geometry_registry_fixture(
                Arc::clone(&gateway),ctx.clone(),2,count,read_only);
            let screen=Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(1600.0,1000.0));
            let work=Rect::from_min_size(egui::pos2(16.0,16.0),egui::vec2(width,950.0));
            let mut draw=|events:Vec<egui::Event>|{
                let mut raw=egui::RawInput{screen_rect:Some(screen),time:Some(ctx.input(|i|i.time)+0.1),
                    predicted_dt:0.1,events,..Default::default()};
                raw.viewports.get_mut(&raw.viewport_id).unwrap().native_pixels_per_point=Some(scale);
                let output=ctx.run(raw,|ctx|{
                    begin_component_geometry();
                    egui::CentralPanel::default().show(ctx,|root|{
                        let mut host=root.new_child(egui::UiBuilder::new()
                            .id_salt("account-scroll-highlight-page").max_rect(work).layout(Layout::top_down(Align::Min)));
                        host.set_clip_rect(work);host.set_width(work.width());
                        page.show_page(&mut host,Arc::clone(&gateway));
                    });
                });
                let samples=finish_component_geometry(screen);
                (output,samples)
            };
            for _ in 0..4{let _=draw(vec![egui::Event::PointerGone]);}
            let (output,samples)=draw(vec![egui::Event::PointerGone]);
            let before=registry_input_targets(&samples,screen,&output);
            assert_registry_input_highlights(&output,&before,&[]);
            let &(first,first_clip,first_id,_)=before.first().expect("initial account editor");
            let pointer=first.intersect(first_clip).center();
            let case=format!("width={width}, scale={scale}, count={count}, read_only={read_only}");
            // Ten reserved 42pt rows and eleven records leave only one
            // row of vertical overflow. A 63pt wheel event can clamp to
            // the bottom (a whole row), even though the request is not
            // row-aligned. Request half a row to exercise a partial cell.
            let _=draw(vec![egui::Event::PointerMoved(pointer)]);
            let _=draw(vec![egui::Event::MouseWheel{unit:egui::MouseWheelUnit::Point,
                delta:egui::vec2(if width<1000.0{-93.0}else{0.0},-21.0),modifiers:egui::Modifiers::NONE}]);
            for _ in 0..12{let _=draw(vec![]);}
            let (output,samples)=draw(vec![egui::Event::PointerGone]);
            let targets=registry_input_targets(&samples,screen,&output);
            assert_registry_input_highlights(&output,&targets,&[]);
            assert!(!targets.iter().any(|(r,_,id,_)|*id==first_id&&(r.top()-first.top()).abs()<=0.5),
                "vertical native scrolling must move or hide the original row: {case}");
            if width<1000.0{
                let first_visible=targets.iter().map(|(r,_,_,_)|r.left()).fold(f32::INFINITY,f32::min);
                assert!(first_visible<first.left()-0.5,
                    "narrow fixture must scroll the native table horizontally: {case}");
            }
            let partial=targets.iter().copied().find(|(r,c,_,_)|
                !c.expand(0.5).contains_rect(*r)&&c.width()>4.0&&c.height()>4.0)
                .expect("non-row-aligned scroll must expose a partially clipped editor");
            let (cell,clip,id,enabled)=partial;
            assert!(targets.iter().all(|(_,_,_,enabled)|*enabled==!read_only),
                "scrolling must preserve permission for every visible editor: {case}");
            assert_eq!(enabled,!read_only);
            let point=cell.intersect(clip).center();
            let _=draw(vec![egui::Event::PointerMoved(point)]);
            let (hover,samples)=draw(vec![egui::Event::PointerMoved(point)]);
            let targets=registry_input_targets(&samples,screen,&hover);
            assert_registry_input_highlights(&hover,&targets,if enabled{std::slice::from_ref(&id)}else{&[]});
            if enabled{
                ctx.memory_mut(|memory|memory.request_focus(id));
                let (focus,samples)=draw(vec![egui::Event::PointerGone]);
                let targets=registry_input_targets(&samples,screen,&focus);
                assert!(ctx.memory(|memory|memory.has_focus(id)),"partially visible editor must receive native focus");
                assert_registry_input_highlights(&focus,&targets,&[id]);
                ctx.memory_mut(|memory|memory.surrender_focus(id));
            }
            let (idle,samples)=draw(vec![egui::Event::PointerGone]);
            let targets=registry_input_targets(&samples,screen,&idle);
            assert_registry_input_highlights(&idle,&targets,&[]);
        }
    }
    fn screen_trace(name:&str,tab:usize,loaded:bool,screen:Vec2,work:Rect)->Vec<Sample>{
        screen_trace_at_scale(name,tab,loaded,screen,work,1.0)
    }
    fn screen_trace_at_scale(name:&str,tab:usize,loaded:bool,screen:Vec2,work:Rect,scale:f32)->Vec<Sample>{
        let ctx=test_context();
        ctx.set_pixels_per_point(scale);
        let gateway:Arc<dyn BandoGateway>=Arc::new(GeometryGateway);
        match name{
            "freight"=>{let mut p=crate::freight_manager::FreightManager::geometry_fixture(gateway,ctx.clone(),tab,loaded);render(&ctx,screen,work,|ui|p.show_page(ui))},
            "history"=>{let mut p=crate::order_history_manager::OrderHistoryManager::geometry_fixture(gateway,ctx.clone(),tab,loaded);render(&ctx,screen,work,|ui|p.show_page(ui))},
            "products"=>{let mut p=crate::product_manager::ProductManager::geometry_fixture(gateway,ctx.clone(),tab,loaded);render(&ctx,screen,work,|ui|p.show_page(ui))},
            "clients"=>{let mut p=crate::client_manager::ClientManager::geometry_fixture(Arc::clone(&gateway),ctx.clone(),tab,loaded);render(&ctx,screen,work,|ui|p.show_page(ui,Arc::clone(&gateway)))},
            "excel"=>{let mut p=crate::excel_manager::ExcelManager::geometry_fixture(gateway,ctx.clone(),tab,loaded);render(&ctx,screen,work,|ui|p.show_page(ui))},
            "settings"=>{let mut p=crate::settings_view::SettingsView::geometry_fixture(Arc::clone(&gateway),ctx.clone(),tab,loaded);render(&ctx,screen,work,|ui|p.show_page(ui,Arc::clone(&gateway)))},
            "settlement"=>{let mut p=crate::daily_settlement_manager::DailySettlementManager::geometry_fixture(gateway,ctx.clone(),tab,loaded);render(&ctx,screen,work,|ui|p.show_page(ui))},
            _=>panic!("unregistered screen {name}")
        }
    }
    /// The production page entrypoints are shared with the existing geometry
    /// fixtures; sweep the actual hit rectangles without clicking or changing data.
    fn audit_highlight_page(name:&str,tabs:usize){
        for (screen,left) in data_geometry_dimensions(){
            let work=Rect::from_min_max(egui::pos2(left,80.0),egui::pos2(screen.x-18.0,screen.y-18.0));
            for tab in 0..tabs{
                let ctx=test_context();
                let gateway:Arc<dyn BandoGateway>=Arc::new(GeometryGateway);
                let label=format!("{name}/{tab} {screen:?}");
                let audit=|page:&mut dyn FnMut(&mut Ui)|{
                    crate::ui_test_support::sweep_highlight_geometry(&ctx,Rect::from_min_size(egui::Pos2::ZERO,screen),&label,|ctx|{
                        egui::CentralPanel::default().show(ctx,|root|{
                            let mut host=root.new_child(egui::UiBuilder::new()
                                .id_salt("actual-highlight-page").max_rect(work).layout(Layout::top_down(Align::Min)));
                            host.set_clip_rect(work);host.set_width(work.width());
                            page(&mut host);
                            record("page content",host.min_rect());
                        });
                    });
                };
                match name{
                    "freight"=>{let mut p=crate::freight_manager::FreightManager::geometry_fixture(gateway,ctx.clone(),tab,true);audit(&mut |ui|p.show_page(ui));},
                    "history"=>{let mut p=crate::order_history_manager::OrderHistoryManager::geometry_fixture(gateway,ctx.clone(),tab,true);audit(&mut |ui|p.show_page(ui));},
                    "products"=>{let mut p=crate::product_manager::ProductManager::geometry_fixture(gateway,ctx.clone(),tab,true);audit(&mut |ui|p.show_page(ui));},
                    "clients"=>{let mut p=crate::client_manager::ClientManager::geometry_fixture(Arc::clone(&gateway),ctx.clone(),tab,true);audit(&mut |ui|p.show_page(ui,Arc::clone(&gateway)));},
                    "excel"=>{let mut p=crate::excel_manager::ExcelManager::geometry_fixture(gateway,ctx.clone(),tab,true);audit(&mut |ui|p.show_page(ui));},
                    "settings"=>{let mut p=crate::settings_view::SettingsView::geometry_fixture(Arc::clone(&gateway),ctx.clone(),tab,true);audit(&mut |ui|p.show_page(ui,Arc::clone(&gateway)));},
                    "settlement"=>{let mut p=crate::daily_settlement_manager::DailySettlementManager::geometry_fixture(gateway,ctx.clone(),tab,true);audit(&mut |ui|p.show_page(ui));},
                    _=>panic!("unregistered highlight screen {name}"),
                }
            }
        }
    }
    #[test] fn highlight_invariance_freight(){audit_highlight_page("freight",3);}
    #[test] fn highlight_invariance_history(){audit_highlight_page("history",1);}
    #[test] fn highlight_invariance_products(){audit_highlight_page("products",5);}
    #[test] fn highlight_invariance_clients(){audit_highlight_page("clients",3);}
    #[test] fn highlight_invariance_excel(){audit_highlight_page("excel",3);}
    #[test] fn highlight_invariance_settings(){audit_highlight_page("settings",3);}
    #[test] fn highlight_invariance_settlement(){audit_highlight_page("settlement",1);}
    #[test]
    fn highlight_invariance_reception(){
        for (screen,_) in data_geometry_dimensions(){
            let ctx=test_context();
            let mut app=crate::BandoEgui::with_layout(crate::layout::LayoutState::default());
            app.gateway=Arc::new(GeometryGateway);
            app.raw_source="합성 발주원문\n검증 수취인 및 상품".into();
            app.analysis=Some(crate::reception_service::ReceptionAnalysis{
                source_recognition:None,
                recognition:serde_json::json!({"recipients":[
                    {"id":"geometry-r1","name":"검증 수취인","address":"합성 주소","mobile":"010-0000-0000","phone":"","note":"","freightCode":"010",
                    "items":[{"id":"geometry-i1","name":"검증 상품","quantity":1}]}
                ]}),
                reference:vec![],client_match:Value::Null,client_candidates:vec![],
                matched_client_name:None,chosen_client_name:None,directory_count:0,linked_spans:vec![]
            });
            crate::ui_test_support::sweep_highlight_geometry(&ctx,Rect::from_min_size(egui::Pos2::ZERO,screen),
                &format!("reception {screen:?}"),|ctx|app.reception(ctx));
        }
    }
    fn first(trace:&[Sample],name:&str)->Rect{
        trace.iter().find(|(kind,_)|*kind==name)
            .unwrap_or_else(||panic!("missing actual {name} allocation")).1
    }
    fn verify_rects(name:&str,tab:usize,work:Rect,trace:&[Sample]){
        assert!(trace.iter().any(|(kind,_)|*kind=="top content"),"{name}/{tab}: missing title/top content");
        for (kind,rect) in trace{
            // Content extent measures logical data, not an allocated widget.
            // A truly empty table has zero content height; its actual viewport
            // and every protected layout rectangle must still be positive.
            let valid_size=match *kind{
                "row content extent"=>rect.width()>0.0&&rect.height()>=0.0,
                // A cursor marker is a point, not a widget. The common
                // header-gap contract independently measures its Y position.
                "management header exit"=>rect.size()==Vec2::ZERO,
                _=>rect.is_positive(),
            };
            assert!([rect.left(),rect.top(),rect.right(),rect.bottom()].iter().all(|v|v.is_finite())
                && valid_size,"{name}/{tab}/{kind}: invalid {rect:?}");
            if *kind=="table header"{
                assert!((rect.height()-theme::MANAGEMENT_TABLE_HEADER_HEIGHT).abs()<=0.5,
                    "{name}/{tab}: header height {rect:?}");
            }
            if *kind=="master card" || *kind=="table header"{
                assert!(rect.left()>=work.left()-0.5 && rect.right()<=work.right()+0.5,
                    "{name}/{tab}/{kind}: horizontal overflow {rect:?} outside {work:?}");
            }
        }
    }
    #[test]
    fn actual_product_chooser_uses_modal_body_not_management_page_anchor(){
        for (width,height) in [(1120.0,760.0),(840.0,500.0)]{
            let ctx=test_context();
            let gateway:Arc<dyn BandoGateway>=Arc::new(GeometryGateway);
            let mut picker=crate::product_manager::ProductManager::geometry_fixture(
                gateway,ctx.clone(),0,true);
            let work=Rect::from_min_size(egui::pos2(120.0,60.0),Vec2::new(width,height));
            let screen=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(width+160.0,height+100.0));
            crate::ui_test_support::enable_unaligned_diagnostics(&ctx);
            let mut measured=Vec::new();
            for frame in 0..12{
                TRACE.with(|trace|*trace.borrow_mut()=Some(Vec::new()));
                let output=ctx.run(egui::RawInput{
                    screen_rect:Some(screen),time:Some(frame as f64*0.05),
                    predicted_dt:0.05,..Default::default()
                },|ctx|{
                    let _=picker.show_selection_modal(ctx,work,"geometry-product-chooser");
                });
                measured=TRACE.with(|trace|trace.borrow_mut().take().unwrap());
                crate::ui_test_support::assert_no_unaligned(&output,&format!("product chooser {width}x{height} frame {frame}"));
            }
            assert!(!measured.iter().any(|(kind,_)|*kind=="top content"),
                "modal must not render the management title or KPI strip");
            let body=first(&measured,"product picker body");
            let card=first(&measured,"master card");
            let rows=first(&measured,"row viewport");
            assert!((body.top()-card.top()).abs()<=1.0,
                "management page anchor leaked into popup: {body:?} {card:?}");
            assert!(card.bottom()<=body.bottom()+2.0,
                "popup list card exceeded its body budget: {card:?} {body:?}");
            assert!(rows.is_positive() && rows.bottom()<=card.bottom()+1.0,
                "popup rows exceeded the card: {rows:?} {card:?}");
        }
    }

    fn audit_unaligned_management(name:&str,tabs:usize){
        for (screen,left) in data_geometry_dimensions(){
            let work=Rect::from_min_max(egui::pos2(left,80.0),egui::pos2(screen.x-18.0,screen.y-18.0));
            for tab in 0..tabs{
                for loaded in [false,true]{
                    let result=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||screen_trace(name,tab,loaded,screen,work)));
                    if let Err(error)=result{
                        eprintln!("UNALIGNED_AUDIT_CASE {name}/{tab} loaded={loaded} screen={screen:?}");
                        std::panic::resume_unwind(error);
                    }
                }
            }
        }
    }
    #[test] fn unaligned_freight(){audit_unaligned_management("freight",3);}
    #[test] fn unaligned_history(){audit_unaligned_management("history",1);}
    #[test] fn unaligned_products(){audit_unaligned_management("products",5);}
    #[test] fn unaligned_clients(){audit_unaligned_management("clients",3);}
    #[test] fn unaligned_excel(){audit_unaligned_management("excel",3);}
    #[test] fn unaligned_settings(){audit_unaligned_management("settings",3);}
    #[test] fn unaligned_settlement(){audit_unaligned_management("settlement",1);}
    #[test]
    fn unaligned_reception_initial_and_populated_frames(){
        for (screen,_) in data_geometry_dimensions(){
            for scale in [1.0_f32,1.25,1.5,1.75,2.0]{
                for populated in [false,true]{
                    let ctx=test_context();
                    ctx.set_pixels_per_point(scale);
                    crate::ui_test_support::enable_unaligned_diagnostics(&ctx);
                    let mut app=crate::BandoEgui::with_layout(crate::layout::LayoutState::default());
                    app.gateway=Arc::new(GeometryGateway);
                    if populated{
                        app.raw_source="합성 발주원문\n검증 수취인 및 상품".into();
                        app.analysis=Some(crate::reception_service::ReceptionAnalysis{
                source_recognition:None,
                            recognition:serde_json::json!({"recipients":[
                                {"id":"geometry-r1","name":"검증 수취인","address":"합성 주소","mobile":"010-0000-0000","phone":"","note":"","freightCode":"010",
                                "items":[{"id":"geometry-i1","name":"검증 상품","quantity":1}]}
                            ]}),
                            reference:vec![],client_match:Value::Null,client_candidates:vec![],
                            matched_client_name:None,chosen_client_name:None,directory_count:0,linked_spans:vec![]
                        });
                    }
                    let rect=Rect::from_min_size(egui::Pos2::ZERO,screen);
                    for frame in 0..12{
                        let output=ctx.run(egui::RawInput{
                            screen_rect:Some(rect),time:Some(frame as f64*0.05),
                            predicted_dt:0.05,..Default::default()
                        },|ctx|app.reception(ctx));
                        crate::ui_test_support::assert_no_unaligned(&output,&format!(
                            "reception {screen:?} scale={scale} populated={populated} frame={frame}"));
                    }
                }
            }
        }
    }


    #[test]
    fn actual_management_pages_allocate_valid_geometry_at_three_work_area_sizes(){
        let cases=[("freight",3),("history",1),("products",5),("clients",3),
            ("excel",3),("settings",3),("settlement",1)];
        for (screen,left) in [(Vec2::new(1920.0,1080.0),380.0),
            (Vec2::new(1366.0,768.0),320.0),(Vec2::new(1280.0,720.0),380.0)]{
            let work=Rect::from_min_max(egui::pos2(left,80.0),
                egui::pos2(screen.x-18.0,screen.y-18.0));
            for (name,tabs) in cases{
                for tab in 0..tabs{
                    for loaded in [false,true]{
                        let trace=screen_trace(name,tab,loaded,screen,work);
                        verify_rects(name,tab,work,&trace);
                    }
                }
            }
        }
    }
    #[test]
    fn actual_management_pages_keep_geometry_at_fractional_display_scales(){
        // Logical work area remains fixed while device pixel density varies.
        // The compact populated pages exercise every management subtab.
        let screen=Vec2::new(1280.0,720.0);
        let work=Rect::from_min_max(egui::pos2(380.0,80.0),egui::pos2(1262.0,702.0));
        let cases=[("freight",3),("history",1),("products",5),("clients",3),
            ("excel",3),("settings",3),("settlement",1)];
        for scale in [1.25_f32,1.5]{
            for (name,tabs) in cases{
                for tab in 0..tabs{
                    eprintln!("FRACTIONAL_GEOMETRY_CASE {name}/{tab} scale={scale}");
                    let trace=screen_trace_at_scale(name,tab,true,screen,work,scale);
                    verify_rects(name,tab,work,&trace);
                }
            }
        }
    }
    #[test]
    fn actual_dual_master_table_header_and_rail_share_geometry(){
        let screen=Vec2::new(1920.0,1080.0);
        let work=Rect::from_min_max(egui::pos2(380.0,80.0),egui::pos2(1902.0,1062.0));
        for name in ["freight","history"]{
            let trace=screen_trace(name,0,true,screen,work);
            let card=first(&trace,"master card");
            let transition=first(&trace,"toolbar transition");
            let header=first(&trace,"table header");
            let rail=first(&trace,"scroll rail");
            let rows=first(&trace,"row viewport");
            let perimeter=first(&trace,"table perimeter");
            let separator=first(&trace,"table scrollbar separator");
            for (a,b) in [(transition.bottom(),header.top()),(header.bottom(),rail.top()),
                (header.bottom(),rows.top()),(rail.bottom(),rows.bottom()),
                (perimeter.bottom(),rows.bottom()),(separator.bottom(),rows.bottom()),
                (separator.center().x,header.right()-10.0),
                (card.left()+theme::SECTION_PADDING+theme::FRAME_STROKE_WIDTH,header.left()),
                (card.right()-theme::SECTION_PADDING-theme::FRAME_STROKE_WIDTH,header.right())]{
                assert!((a-b).abs()<=0.5,"{name}: master boundary drift {a} -> {b}");
            }
            assert!((transition.height()-(theme::SECTION_DIVIDER_GAP
                +theme::SOFT_DIVIDER_WIDTH+theme::SECTION_DIVIDER_GAP)).abs()<=0.5);
        }
    }

    #[test]
    fn actual_reception_four_panes_keep_their_rects_during_pending_analysis(){
        let names=["kakao pane","source pane","details pane","orders pane"];
        for screen in [Vec2::new(1920.0,1080.0),Vec2::new(1366.0,768.0),Vec2::new(1280.0,720.0)]{
            let draw=|pending:bool|{
                let ctx=test_context();
                let mut app=crate::BandoEgui::with_layout(crate::layout::LayoutState::default());
                app.gateway=Arc::new(GeometryGateway);
                app.analysis_pending=pending;
                let mut last=Vec::new();
                for _ in 0..3{
                    TRACE.with(|trace|*trace.borrow_mut()=Some(Vec::new()));
                    crate::ui_test_support::begin_component_geometry();
                    let _=ctx.run(egui::RawInput{
                        screen_rect:Some(Rect::from_min_size(egui::Pos2::ZERO,screen)),
                        ..Default::default()
                    },|ctx|{
                        crate::ui_test_support::begin_component_geometry();
                        app.reception(ctx);
                    });
                    let components=crate::ui_test_support::finish_component_geometry(Rect::from_min_size(egui::Pos2::ZERO,screen));
                    crate::ui_test_support::assert_independent_control_hits(&components,
                        Rect::from_min_size(egui::Pos2::ZERO,screen),"actual reception");
                    crate::ui_test_support::assert_component_roles(&components,&["card"]);
                    last=TRACE.with(|trace|trace.borrow_mut().take().unwrap());
                }
                names.iter().map(|name|(*name,first(&last,name))).collect::<Vec<_>>()
            };
            let base=draw(false);
            let pending=draw(true);
            assert_layout_rects_invariant(&base,&pending);
            if screen.x==1920.0{
                let reference=[(6.0,401.0),(407.0,822.0),(828.0,1558.0),(1564.0,1914.0)];
                for ((name,rect),(left,right)) in base.iter().zip(reference){
                    assert!((rect.left()-left).abs()<=0.5&&(rect.right()-right).abs()<=0.5,
                        "{name} does not match approved 1920 reference {left}..{right}: {rect:?}");
                }
            }
            for pair in base.windows(2){
                assert!(pair[0].1.is_positive() && pair[1].1.is_positive());
                assert!((pair[1].1.left()-pair[0].1.right()-crate::layout::SPLITTER).abs()<=0.5,
                    "reception pane spacing drift at {screen:?}: {pair:?}");
            }
        }
    }


    // The five production single-table screens must retain their actual
    // fixed allocations while the same page receives new read results.
    // A native scrollbar may occupy horizontal space when records overflow;
    // only the row viewport's right edge is allowed to change for that reason.
    fn compare_data_state_geometry(name:&str,phase:&str,base:&[Sample],next:&[Sample],table_required:bool){
        let fixed=|samples:&[Sample]|samples.iter().copied()
            .filter(|(kind,_)|matches!(*kind,"top content"|"master card")).collect::<Vec<_>>();
        let a=fixed(base);let b=fixed(next);
        assert!(a.iter().any(|(kind,_)|*kind=="master card"),"{name}/{phase}: no master card");
        assert_eq!(a.len(),b.len(),"{name}/{phase}: fixed allocation count changed");
        for ((kind,old),(other,new)) in a.iter().zip(&b){
            assert_eq!(kind,other,"{name}/{phase}: protected slot identity changed");
            for (edge,x,y) in [("left",old.left(),new.left()),("right",old.right(),new.right()),
                ("top",old.top(),new.top()),("bottom",old.bottom(),new.bottom())]{
                assert!((x-y).abs()<=0.5,"{name}/{phase}/{kind}/{edge}: {x} -> {y}");
            }
        }
        if !table_required && !next.iter().any(|(kind,_)|*kind=="table header"){return;}
        for kind in ["toolbar transition","table header","scroll rail"]{
            let old=first(base,kind);let new=first(next,kind);
            for (edge,x,y) in [("left",old.left(),new.left()),("right",old.right(),new.right()),
                ("top",old.top(),new.top()),("bottom",old.bottom(),new.bottom())]{
                assert!((x-y).abs()<=0.5,"{name}/{phase}/{kind}/{edge}: {x} -> {y}");
            }
        }
        let old=first(base,"row viewport");let new=first(next,"row viewport");
        for (edge,x,y) in [("left",old.left(),new.left()),("top",old.top(),new.top()),
            ("bottom",old.bottom(),new.bottom())]{
            assert!((x-y).abs()<=0.5,"{name}/{phase}/row viewport/{edge}: {x} -> {y}");
        }
    }
    fn assert_visible_data_rows(name:&str,trace:&[Sample],expected:usize){
        let rows=trace.iter().filter(|(kind,_)|*kind=="data row")
            .map(|(_,rect)|*rect).collect::<Vec<_>>();
        if expected<=1{
            assert_eq!(rows.len(),expected,"{name}: actual rendered data row count");
        }else{
            assert!(rows.len()>=2 && rows.len()<expected,
                "{name}: expected virtualized populated rows, rendered {} of {expected}",rows.len());
        }
        for row in &rows{
            assert!(row.is_positive(),"{name}: invalid actual row {row:?}");
        }
        for pair in rows.windows(2){
            assert!(pair[1].top()>=pair[0].bottom()-0.5,
                "{name}: actual data rows overlap {pair:?}");
        }
    }
    // Compare the protected allocations on every sampled transition frame,
    // not just the final settled frame. Scrollbar interpolation can change
    // the row viewport's right edge; it cannot move title/header/card edges.
    fn assert_transition_frame_geometry(name:&str,frame:usize,
        settled:&[Sample],current:&[Sample],editor:bool){
        let phase=format!("transient frame {frame}");
        if editor{
            compare_top_slots(name,&phase,settled,current);
            let fixed=|trace:&[Sample]|trace.iter().find(|(role,_)|
                matches!(*role,"master card"|"section card")).map(|(_,r)|*r);
            match (fixed(settled),fixed(current)){
                (Some(a),Some(b))=>assert!((a.left()-b.left()).abs()<=0.5
                    &&(a.top()-b.top()).abs()<=0.5,
                    "{name}/{phase}: primary origin drift {a:?} -> {b:?}"),
                (None,None)=>{},
                _=>panic!("{name}/{phase}: primary card appeared/disappeared"),
            }
        }else{
            let requires_table=settled.iter().any(|(role,_)|*role=="table header");
            assert_eq!(requires_table,current.iter().any(|(role,_)|*role=="table header"),
                "{name}/{phase}: table header appeared/disappeared");
            if requires_table{
                let stable=first(settled,"row viewport");
                let now=first(current,"row viewport");
                if (stable.bottom()-now.bottom()).abs()>0.5{
                    let extent=|trace:&[Sample]|trace.iter()
                        .find(|(role,_)|*role=="row content extent").map(|(_,rect)|rect.size());
                    eprintln!("TRANSIENT_VIEWPORT_DIAGNOSTIC {name}/{phase}: settled={stable:?} current={now:?} settled_content={:?} current_content={:?} settled_rail={:?} current_rail={:?}",
                        extent(settled),extent(current),first(settled,"scroll rail"),first(current,"scroll rail"));
                }
            }
            compare_data_state_geometry(name,&phase,settled,current,requires_table);
        }
    }
    fn render_transition(ctx:&egui::Context,screen:Vec2,work:Rect,
        page:impl FnMut(&mut Ui),name:&str,editor:bool,check:bool)->Vec<Sample>{
        let mut frames=Vec::new();
        let settled=render_observed(ctx,screen,work,page,|frame,trace|{
            if check{frames.push((frame,trace.to_vec()));}
        });
        for (frame,trace) in &frames{
            assert_transition_frame_geometry(name,*frame,&settled,trace,editor);
        }
        settled
    }
    #[test]
    #[should_panic(expected="transient frame 2")]
    fn transient_detector_rejects_one_frame_drift_even_if_final_frame_recovers(){
        let card=Rect::from_min_size(egui::pos2(16.0,100.0),Vec2::new(500.0,400.0));
        let stable=[("master card",card)];
        let shifted=[("master card",card.translate(Vec2::new(0.0,2.0)))];
        assert_transition_frame_geometry("synthetic",1,&stable,&stable,false);
        assert_transition_frame_geometry("synthetic",2,&stable,&shifted,false);
        assert_transition_frame_geometry("synthetic",3,&stable,&stable,false);
    }
    fn exercise_data_transitions<P>(
        name:&str,ctx:&egui::Context,screen:Vec2,work:Rect,page:&mut P,
        mut show:impl FnMut(&mut P,&mut Ui),
        begin:impl Fn(&mut P)->Box<dyn FnOnce(Result<usize,String>)>,
        failed:impl Fn(&P)->bool,
    )->Vec<Sample>{
        let mut established=false;
        let mut draw=|page:&mut P|{
            // First mount has no previous frame; subsequent state changes
            // are measured from the first frame through the settled frame.
            let trace=render_transition(ctx,screen,work,|ui|show(page,ui),name,false,established);
            established=true;
            trace
        };
        // Keep the sender alive across real render frames: this is an
        // actually pending receiver, not just a false loaded boolean.
        let finish=begin(page);
        let pending=draw(page);
        assert_visible_data_rows(name,&pending,0);
        finish(Err("합성 조회 실패: 길이가 긴 오류 메시지의 UI 밀림 검증".into()));
        let initial_error=draw(page);
        assert!(failed(page),"{name}: initial failure was not consumed");
        let finish=begin(page);
        let retry_pending=draw(page);
        assert_visible_data_rows(name,&retry_pending,0);
        assert!(!failed(page),"{name}: retry did not clear the previous error");
        finish(Ok(0));
        let empty=draw(page);
        assert!(!failed(page),"{name}: successful empty response did not clear failure");
        assert_visible_data_rows(name,&empty,0);
        for (phase,trace) in [("initial pending",&pending),("initial error",&initial_error),
            ("initial retry pending",&retry_pending)]{
            compare_data_state_geometry(name,phase,&empty,trace,name!="freight");
        }
        let finish=begin(page);
        finish(Ok(1));
        let single=draw(page);
        assert_visible_data_rows(name,&single,1);
        compare_data_state_geometry(name,"one row",&empty,&single,true);
        let finish=begin(page);
        let refreshing=draw(page);
        compare_data_state_geometry(name,"refresh pending",&empty,&refreshing,true);
        finish(Ok(64));
        let populated=draw(page);
        assert_visible_data_rows(name,&populated,64);
        compare_data_state_geometry(name,"64 rows",&empty,&populated,true);
        let finish=begin(page);
        let populated_pending=draw(page);
        assert!(!failed(page),"{name}: populated refresh must start without an error");
        assert_visible_data_rows(name,&populated_pending,64);
        compare_data_state_geometry(name,"populated refresh pending",&populated,&populated_pending,true);
        finish(Err("합성 재조회 실패: 데이터 로딩 이후 오류".into()));
        let error=draw(page);
        assert!(failed(page),"{name}: refresh failure was not consumed");
        assert_visible_data_rows(name,&error,64);
        compare_data_state_geometry(name,"refresh error",&populated,&error,true);
        let finish=begin(page);
        let retry=draw(page);
        assert!(!failed(page),"{name}: populated retry must clear failure");
        assert_visible_data_rows(name,&retry,64);
        compare_data_state_geometry(name,"populated retry pending",&populated,&retry,true);
        // The shared refresh fixture models an interrupted worker by
        // dropping its completion, consistently across management tables.
        drop(finish);
        let disconnected=draw(page);
        assert!(failed(page),"{name}: interrupted read was not consumed");
        assert_visible_data_rows(name,&disconnected,64);
        compare_data_state_geometry(name,"disconnected read",&populated,&disconnected,true);
        let finish=begin(page);
        let reconnecting=draw(page);
        assert!(!failed(page),"{name}: reconnect must clear the old error");
        assert_visible_data_rows(name,&reconnecting,64);
        compare_data_state_geometry(name,"reconnect pending",&populated,&reconnecting,true);
        finish(Ok(64));
        let recovered=draw(page);
        assert!(!failed(page),"{name}: retry did not clear failure");
        assert_visible_data_rows(name,&recovered,64);
        compare_data_state_geometry(name,"recovered",&empty,&recovered,true);
        // The scrollbar exception only applies to differing row counts.
        // A fully restored result must also restore the viewport right edge.
        let stable=|trace:&[Sample]|trace.iter().copied().filter(|(role,_)|
            matches!(*role,"top content"|"master card"|"toolbar transition"|"table header"|"scroll rail"|"row viewport")).collect::<Vec<_>>();
        assert_layout_rects_invariant(&stable(&populated),&stable(&recovered));
        println!("GEOMETRY_DATA_TRANSITIONS {name} {screen:?}: pending/error/empty/one/many/disconnected/recovered");
        recovered
    }

    #[test]
    fn actual_toolbar_captions_fit_and_center_after_control_font_change(){
        use crate::ui_test_support::{begin_component_geometry,finish_component_geometry};
        fn ink(shape:&egui::Shape,clip:Rect,label:&str,out:&mut Vec<(Rect,Rect,f32)>){
            match shape{
                egui::Shape::Text(text) if text.galley.text()==label && !text.galley.elided &&
                    text.galley.mesh_bounds.is_positive()=>{
                    out.push((text.galley.mesh_bounds.translate(text.pos.to_vec2()),clip,
                        text.galley.job.sections[0].format.font_id.size));
                }
                egui::Shape::Vec(shapes)=>for shape in shapes{ink(shape,clip,label,out);}
                _=>{}
            }
        }
        let mut failures=Vec::new();
        for (screen_width,height,ppp) in [(1920.0,1080.0,1.0),(1536.0,864.0,1.25),(1280.0,720.0,1.5)]{
            let screen=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(screen_width,height));
            let check=|page:&str,labels:&[(&str,&str)],draw:&mut dyn FnMut(&mut Ui),ctx:&egui::Context,
                failures:&mut Vec<String>|{
                let mut samples=Vec::new();
                let mut output=egui::FullOutput::default();
                for _ in 0..4{
                    output=ctx.run(egui::RawInput{screen_rect:Some(screen),..Default::default()},|ctx|{
                        begin_component_geometry();
                        egui::CentralPanel::default().show(ctx,|ui|draw(ui));
                    });
                    samples=finish_component_geometry(screen);
                }
                let epsilon=1.0/ppp+0.01;
                for &(label,role) in labels{
                    let mut paints=Vec::new();
                    for shape in &output.shapes{ink(&shape.shape,shape.clip_rect,label,&mut paints);}
                    let entries=paints.iter().filter_map(|&(glyph,clip,size)|{
                        samples.iter().find(|s|s.role==role&&s.rect.contains(glyph.center()))
                            .map(|control|(glyph,clip,size,control.rect,control.clip))
                    }).collect::<Vec<_>>();
                    if entries.is_empty(){
                        failures.push(format!("{page} {screen_width}/{ppp} {label}: missing production {role} paint"));
                    }
                    for (glyph,clip,size,control,outer_clip) in entries{
                        let inset=control.shrink2(Vec2::new(2.0,2.0));
                        if size!=16.0 || !clip.expand(0.1).contains_rect(glyph)
                            || !inset.contains_rect(glyph)
                            || !outer_clip.expand(epsilon).contains_rect(control)
                            || (control.center().y-glyph.center().y).abs()>epsilon
                            || (role=="input"&&(control.center().x-glyph.center().x).abs()>epsilon){
                            failures.push(format!("{page} {screen_width}/{ppp} {label}: {size}pt ink {glyph:?}, clip {clip:?}, control {control:?}, parent {outer_clip:?}"));
                        }
                    }
                }
            };
            let context=||{let ctx=test_context();ctx.set_pixels_per_point(ppp);ctx};
            let g:Arc<dyn BandoGateway>=Arc::new(GeometryGateway);
            let ctx=context();
            let mut history=crate::order_history_manager::OrderHistoryManager::geometry_fixture(Arc::clone(&g),ctx.clone(),0,true);
            history.geometry_seed_toolbar();
            check("history",&[("전체 판매 경로","dropdown"),("접수일 기준","dropdown")],
                &mut |ui|history.show_page(ui),&ctx,&mut failures);
            let ctx=context();
            let mut product=crate::product_manager::ProductManager::geometry_fixture(Arc::clone(&g),ctx.clone(),0,true);
            check("product",&[("Excel 관리","dropdown")],&mut |ui|product.show_page(ui),&ctx,&mut failures);
            let ctx=context();
            let mut cli=crate::client_manager::ClientManager::geometry_fixture(Arc::clone(&g),ctx.clone(),0,true);
            check("clients",&[("Excel 관리","button")],&mut |ui|cli.show_page(ui,Arc::clone(&g)),&ctx,&mut failures);
            let ctx=context();
            let mut freight=crate::freight_manager::FreightManager::geometry_fixture(Arc::clone(&g),ctx.clone(),0,true);
            check("freight",&[("공장","dropdown"),("전체 상품","dropdown"),("배송 그룹 선택","dropdown")],
                &mut |ui|freight.show_page(ui),&ctx,&mut failures);
            let ctx=context();
            check("reception",&[("선불","dropdown")],&mut |ui|{
                ui.spacing_mut().interact_size.y=theme::INPUT_HEIGHT;
                crate::dropdown::reception_cod_dropdown(ui,Some(false),(true,false,true));
            },&ctx,&mut failures);
            let ctx=context();
            let mut date="2026-12-21".to_owned();
            let mut month=chrono::NaiveDate::from_ymd_opt(2026,12,1).unwrap();
            check("date selector",&[("2026-12-21","input")],&mut |ui|{
                crate::navigation::range_date_picker(ui,false,&mut date,&mut month,"caption-fixture");
            },&ctx,&mut failures);
        }
        assert!(failures.is_empty(),"production toolbar caption regressions:\n{}",failures.join("\n"));
    }

    #[test]
    fn system_information_and_review_cards_render_complete_16pt_values(){
        use crate::ui_test_support::{painted_labels,painted_text_rects};
        for scale in [1.0_f32,1.25,1.5]{
            let ctx=test_context();
            ctx.set_pixels_per_point(scale);
            let screen=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(1920.0/scale,1080.0/scale));
            let gateway:Arc<dyn BandoGateway>=Arc::new(GeometryGateway);
            let mut page=crate::settings_view::SettingsView::geometry_fixture(Arc::clone(&gateway),ctx.clone(),6,true);
            let status=crate::address_service::display_status();
            let mut result=egui::FullOutput::default();
            for _ in 0..4{
                result=ctx.run(egui::RawInput{screen_rect:Some(screen),..Default::default()},|ctx|{
                    egui::CentralPanel::default().show(ctx,|ui|page.show_page(ui,Arc::clone(&gateway)));
                });
            }
            let assert_font=|out:&egui::FullOutput,value:&str|{
                let labels=painted_labels(out,screen);
                let glyph=labels.iter().find(|item|item.text==value).unwrap_or_else(||panic!("missing text at {scale}: {value}"));
                assert_eq!(glyph.font.as_ref().map(|font|font.size),Some(16.0),"{value}");
                assert!(painted_text_rects(out,value).iter().any(|(_,clip)|
                    clip.expand(1.0/scale).contains_rect(glyph.ink)),"clipped text at {scale}: {value}");
            };
            for value in [status.as_str(),"설치 후 매일 첫 실행 시 업데이트를 확인합니다.",
                concat!("v",env!("CARGO_PKG_VERSION")),option_env!("BANDO_BUILD_ID").unwrap_or("미지정")]{
                assert_font(&result,value);
            }
            let out=ctx.run(egui::RawInput{screen_rect:Some(screen),..Default::default()},|ctx|{
                egui::CentralPanel::default().show(ctx,|ui|{
                    crate::card::review_message(ui,theme::ReviewTone::Info,"대리발송 송하인",
                        ["합성 거래처 / 02-0000-0003 / 서울특별시 중구 세종대로 3"]);
                    crate::card::review_message(ui,theme::ReviewTone::Action,"주소 확인",
                        ["받는 사람의 배송 주소를 확인해 주세요."]);
                    crate::card::review_address_lead(ui,theme::ReviewTone::Error,"주소 오류","주소를 다시 검색하세요.");
                });
            });
            for value in ["대리발송 송하인","합성 거래처 / 02-0000-0003 / 서울특별시 중구 세종대로 3",
                "주소 확인","받는 사람의 배송 주소를 확인해 주세요.","주소 오류","주소를 다시 검색하세요."]{
                assert_font(&out,value);
            }
        }
    }

    #[test]
    fn production_form_controls_paint_full_16pt_text_and_clear_dividers(){
        use crate::ui_test_support::{begin_component_geometry,finish_component_geometry};
        fn paint(shape:&egui::Shape,clip:Rect,label:&str)->Option<(Rect,Rect,f32)>{
            match shape{
                egui::Shape::Text(text) if text.galley.text()==label&&!text.galley.elided=>
                    Some((text.galley.mesh_bounds.translate(text.pos.to_vec2()),clip,
                        text.galley.job.sections[0].format.font_id.size)),
                egui::Shape::Vec(shapes)=>shapes.iter().find_map(|s|paint(s,clip,label)),
                _=>None,
            }
        }
        for scale in [1.0_f32,1.25,1.5]{
            let ctx=test_context();
            ctx.set_pixels_per_point(scale);
            let screen=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(1920.0/scale,1080.0/scale));
            let mut search=String::new();
            let mut checked=false;
            let mut name=String::new();
            let mut output=egui::FullOutput::default();
            let mut controls=Vec::new();
            for _ in 0..4{
                begin_component_geometry();
                output=ctx.run(egui::RawInput{screen_rect:Some(screen),..Default::default()},|ctx|{
                    egui::CentralPanel::default().show(ctx,|ui|{
                        crate::input::management_search_field(ui,&mut search,240.0,"거래처 / 주문 내용 검색");
                        crate::popup::interview_multi_title(ui,"어떤 방법으로 주문을 받나요?");
                        crate::checkbox::checkbox(ui,&mut checked,"카카오톡으로 받습니다.",true);
                        let width=crate::popup::measured_form_label_width(ui.ctx(),["출고지 명칭"],true);
                        crate::popup::worksheet_contact_labeled_grid(ui,width,|form|{
                            crate::popup::worksheet_labeled_grid_row(form,
                                crate::ui_primitives::FormLabel::required("출고지 명칭",true),width,|field|{
                                    crate::input::flexible_text_field(field,&mut name,428.0,"예: 매장1, 공장2, 창고");
                                });
                        });
                    });
                });
                controls=finish_component_geometry(screen);
            }
            let tolerance=1.0/scale+0.01;
            for (label,role) in [("거래처 / 주문 내용 검색",Some("input")),
                ("어떤 방법으로 주문을 받나요?",None),("여러 개 선택 가능",None),
                ("카카오톡으로 받습니다.",Some("checkbox")),("출고지 명칭",Some("form label")),
                ("예: 매장1, 공장2, 창고",Some("input"))]{
                let (glyph,clip,size)=output.shapes.iter().find_map(|s|paint(&s.shape,s.clip_rect,label))
                    .unwrap_or_else(||panic!("{scale}: missing or shortened {label}"));
                assert_eq!(size,16.0,"{scale}: {label}");
                assert!(clip.expand(tolerance).contains_rect(glyph),"{scale}: {label}: {glyph:?} / {clip:?}");
                if let Some(role)=role{
                    assert!(controls.iter().any(|c| c.role==role&&c.rect.expand(tolerance).contains_rect(glyph)),
                        "{scale}: {label} extends outside the native {role}");
                }
            }
            let divider=controls.iter().find(|c|c.role=="editor grid divider").unwrap().rect;
            let heading=controls.iter().find(|c|c.role=="form label").unwrap().rect;
            let field=controls.iter().find(|c|c.role=="input"&&c.rect.center().y>divider.top()).unwrap().rect;
            let left=divider.left()-heading.right();
            let right=field.left()-divider.right();
            assert!(left>=5.0&&right>=5.0&&(left-right).abs()<=tolerance,
                "{scale}: delivery rule gaps differ: {left} / {right}");
        }
    }

    fn data_geometry_dimensions()->[(Vec2,f32);3]{
        [(Vec2::new(1920.0,1080.0),380.0),
         (Vec2::new(1366.0,768.0),320.0),(Vec2::new(1280.0,720.0),380.0)]
    }
    #[test]
    fn actual_freight_table_keeps_fixed_slots_through_populated_read_transitions(){
        for (screen,left) in data_geometry_dimensions(){
            let work=Rect::from_min_max(egui::pos2(left,80.0),
                egui::pos2(screen.x-18.0,screen.y-18.0));
            let ctx=test_context();
            let gateway:Arc<dyn BandoGateway>=Arc::new(GeometryGateway);
            let mut page=crate::freight_manager::FreightManager::geometry_fixture(Arc::clone(&gateway),ctx.clone(),0,false);
            exercise_data_transitions("freight",&ctx,screen,work,&mut page,
                |p,ui|p.show_page(ui),|p|p.geometry_begin_read(),|p|p.geometry_read_failed());
        }
    }

    #[test]
    fn actual_history_table_keeps_fixed_slots_through_populated_read_transitions(){
        for (screen,left) in data_geometry_dimensions(){
            let work=Rect::from_min_max(egui::pos2(left,80.0),
                egui::pos2(screen.x-18.0,screen.y-18.0));
            let ctx=test_context();
            let gateway:Arc<dyn BandoGateway>=Arc::new(GeometryGateway);
            let mut page=crate::order_history_manager::OrderHistoryManager::geometry_fixture(Arc::clone(&gateway),ctx.clone(),0,false);
            let recovered=exercise_data_transitions("history",&ctx,screen,work,&mut page,
                |p,ui|p.show_page(ui),|p|p.geometry_begin_read(),|p|p.geometry_read_failed());
            page.geometry_expand_first();
            let expanded=render(&ctx,screen,work,|ui|page.show_page(ui));
            compare_data_state_geometry("history","expanded order",&recovered,&expanded,true);
            assert_visible_data_rows("history",&expanded,65);
            assert_eq!(expanded.iter().filter(|(kind,_)|*kind=="history detail row").count(),1,
                "expanded recipient detail must actually render");
        }
    }

    #[test]
    fn actual_products_table_keeps_fixed_slots_through_populated_read_transitions(){
        for (screen,left) in data_geometry_dimensions(){
            let work=Rect::from_min_max(egui::pos2(left,80.0),
                egui::pos2(screen.x-18.0,screen.y-18.0));
            let ctx=test_context();
            let gateway:Arc<dyn BandoGateway>=Arc::new(GeometryGateway);
            let mut page=crate::product_manager::ProductManager::geometry_fixture(Arc::clone(&gateway),ctx.clone(),0,false);
            exercise_data_transitions("products",&ctx,screen,work,&mut page,
                |p,ui|p.show_page(ui),|p|p.geometry_begin_read(),|p|p.geometry_read_failed());
        }
    }

    #[test]
    fn actual_clients_table_keeps_fixed_slots_through_populated_read_transitions(){
        for (screen,left) in data_geometry_dimensions(){
            let work=Rect::from_min_max(egui::pos2(left,80.0),
                egui::pos2(screen.x-18.0,screen.y-18.0));
            let ctx=test_context();
            let gateway:Arc<dyn BandoGateway>=Arc::new(GeometryGateway);
            let mut page=crate::client_manager::ClientManager::geometry_fixture(Arc::clone(&gateway),ctx.clone(),0,false);
            exercise_data_transitions("clients",&ctx,screen,work,&mut page,
                |p,ui|p.show_page(ui,Arc::clone(&gateway)),|p|p.geometry_begin_read(),|p|p.geometry_read_failed());
        }
    }

    #[test]
    fn actual_excel_table_keeps_fixed_slots_through_populated_read_transitions(){
        for (screen,left) in data_geometry_dimensions(){
            let work=Rect::from_min_max(egui::pos2(left,80.0),
                egui::pos2(screen.x-18.0,screen.y-18.0));
            let ctx=test_context();
            let gateway:Arc<dyn BandoGateway>=Arc::new(GeometryGateway);
            let mut page=crate::excel_manager::ExcelManager::geometry_fixture(Arc::clone(&gateway),ctx.clone(),0,false);
            exercise_data_transitions("excel",&ctx,screen,work,&mut page,
                |p,ui|p.show_page(ui),|p|p.geometry_begin_read(),|p|p.geometry_read_failed());
        }
    }


    // Multi-card editors deliberately expand their internal data regions.
    // Compare protected top allocations and actual card origins rather than
    // requiring the number of rows or an intentionally elastic list to stay fixed.
    fn compare_top_slots(name:&str,phase:&str,before:&[Sample],after:&[Sample]){
        let fixed=|trace:&[Sample]|trace.iter().copied().filter(|(kind,_)|*kind=="top content").collect::<Vec<_>>();
        let a=fixed(before);let b=fixed(after);
        assert!(!a.is_empty(),"{name}: missing measured top content");
        assert_eq!(a.len(),b.len(),"{name}/{phase}: title/tab slot count");
        assert_layout_rects_invariant(&a,&b);
    }
    fn primary_card(trace:&[Sample])->Rect{
        trace.iter().find(|(kind,_)|matches!(*kind,"master card"|"section card"))
            .expect("missing measured primary card").1
    }
    fn compare_primary_origin(name:&str,phase:&str,before:&[Sample],after:&[Sample]){
        let a=primary_card(before);let b=primary_card(after);
        assert!((a.left()-b.left()).abs()<=0.5 && (a.top()-b.top()).abs()<=0.5,
            "{name}/{phase}: primary card origin drift {a:?} -> {b:?}");
    }
    fn assert_data_kind(name:&str,trace:&[Sample],kind:&str,count:usize){
        let measured=trace.iter().filter(|(role,_)|*role==kind).map(|(_,rect)|*rect).collect::<Vec<_>>();
        assert!(!measured.is_empty(),"{name}: {kind} fixture never reached actual renderer");
        if count==1{assert_eq!(measured.len(),1,"{name}: unexpected one-record row count");}
        for rect in &measured{assert!(rect.is_positive(),"{name}: invalid {kind} {rect:?}");}
        for pair in measured.windows(2){
            assert!(pair[1].top()>=pair[0].bottom()-0.5,"{name}: {kind} overlap {pair:?}");
        }
    }
    fn exercise_editor_transitions<P>(
        name:&str,ctx:&egui::Context,screen:Vec2,work:Rect,page:&mut P,
        mut show:impl FnMut(&mut P,&mut Ui),
        begin:impl Fn(&mut P)->Box<dyn FnOnce(Result<usize,String>)>,
        failed:impl Fn(&P)->bool, data_roles:&[&str],
    )->Vec<Sample>{
        let mut established=false;
        let mut draw=|page:&mut P|{
            // First mount has no previous frame; subsequent state changes
            // are measured from the first frame through the settled frame.
            let trace=render_transition(ctx,screen,work,|ui|show(page,ui),name,true,established);
            established=true;
            trace
        };
        let finish=begin(page);
        let pending=draw(page);
        finish(Err("합성 최초 조회 오류 — 긴 문구에도 제목과 탭이 이동하지 않아야 함".into()));
        let error=draw(page);
        assert!(failed(page),"{name}: initial error not consumed");
        let finish=begin(page);
        let retry_pending=draw(page);
        assert!(!failed(page),"{name}: initial retry did not clear error");
        finish(Ok(0));
        let empty=draw(page);
        assert!(!failed(page),"{name}: empty recovery failed");
        for (phase,trace) in [("pending",&pending),("error",&error),("retry pending",&retry_pending)]{
            compare_top_slots(name,phase,&empty,trace);
        }
        begin(page)(Ok(1));
        let single=draw(page);
        begin(page)(Ok(64));
        let many=draw(page);
        for kind in data_roles{
            assert_data_kind(name,&single,kind,1);
            assert_data_kind(name,&many,kind,64);
        }
        for (phase,trace) in [("single",&single),("many",&many)]{
            compare_top_slots(name,phase,&empty,trace);
            compare_primary_origin(name,phase,&empty,trace);
        }
        let finish=begin(page);
        let refresh=draw(page);
        compare_top_slots(name,"refresh",&many,&refresh);
        compare_primary_origin(name,"refresh",&many,&refresh);
        finish(Err("합성 재조회 오류".into()));
        let failed_trace=draw(page);
        assert!(failed(page),"{name}: refresh error not consumed");
        compare_top_slots(name,"refresh error",&many,&failed_trace);
        compare_primary_origin(name,"refresh error",&many,&failed_trace);
        let finish=begin(page);
        let retry=draw(page);
        assert!(!failed(page),"{name}: refresh retry did not clear error");
        compare_top_slots(name,"retry pending",&many,&retry);
        compare_primary_origin(name,"retry pending",&many,&retry);
        if matches!(name,"categories"|"model groups"|"aliases"|"brands"){
            finish(Err("조회 작업이 중단되었습니다.".into()));
        }else{
            drop(finish);
        }
        let disconnected=draw(page);
        assert!(failed(page),"{name}: interrupted read was not consumed");
        compare_top_slots(name,"disconnected",&many,&disconnected);
        compare_primary_origin(name,"disconnected",&many,&disconnected);
        let finish=begin(page);
        let reconnecting=draw(page);
        assert!(!failed(page),"{name}: reconnect did not clear error");
        compare_top_slots(name,"reconnecting",&many,&reconnecting);
        compare_primary_origin(name,"reconnecting",&many,&reconnecting);
        finish(Ok(64));
        let recovered=draw(page);
        assert!(!failed(page),"{name}: recovery failed");
        compare_top_slots(name,"recovery",&many,&recovered);
        compare_primary_origin(name,"recovery",&many,&recovered);
        let fixed=|trace:&[Sample]|trace.iter().copied().filter(|(kind,_)|
            matches!(*kind,"master card"|"section card"|"table header"|"toolbar transition"|"scroll rail"|"account viewport")).collect::<Vec<_>>();
        let a=fixed(&many);let b=fixed(&recovered);
        assert!(!a.is_empty(),"{name}: no fixed editor allocations");
        assert_layout_rects_invariant(&a,&b);
        println!("GEOMETRY_EDITOR_TRANSITIONS {name} {screen:?}");
        recovered
    }
    #[test]
    fn actual_freight_subtabs_keep_fixed_slots_through_populated_reads(){
        for (screen,left) in data_geometry_dimensions(){
            let work=Rect::from_min_max(egui::pos2(left,80.0),egui::pos2(screen.x-18.0,screen.y-18.0));
            for tab in 1..3{
                let ctx=test_context();
                let gateway:Arc<dyn BandoGateway>=Arc::new(GeometryGateway);
                let mut page=crate::freight_manager::FreightManager::geometry_fixture(gateway,ctx.clone(),tab,false);
                // Initial loading is the approved placeholder for both lists.
                exercise_data_transitions("freight",&ctx,screen,work,&mut page,|p,ui|p.show_page(ui),
                    |p|p.geometry_begin_read(),|p|p.geometry_read_failed());
            }
        }
    }
    #[test]
    fn actual_catalog_subtabs_render_populated_records_and_recover_from_errors(){
        for (screen,left) in data_geometry_dimensions(){
            let work=Rect::from_min_max(egui::pos2(left,80.0),egui::pos2(screen.x-18.0,screen.y-18.0));
            for (tab,name) in [(1,"categories"),(2,"model groups"),(3,"aliases"),(4,"brands")]{
                let ctx=test_context();
                let gateway:Arc<dyn BandoGateway>=Arc::new(GeometryGateway);
                let mut page=crate::product_manager::ProductManager::geometry_fixture(gateway,ctx.clone(),tab,false);
                exercise_editor_transitions(name,&ctx,screen,work,&mut page,|p,ui|p.show_page(ui),
                    |p|p.geometry_begin_read(),|p|p.geometry_read_failed(),&["catalog data row"]);
            }
        }
    }
    #[test]
    fn actual_excel_store_and_archive_tabs_render_populated_records(){
        for (screen,left) in data_geometry_dimensions(){
            let work=Rect::from_min_max(egui::pos2(left,80.0),egui::pos2(screen.x-18.0,screen.y-18.0));
            for tab in 1..3{
                let ctx=test_context();
                let gateway:Arc<dyn BandoGateway>=Arc::new(GeometryGateway);
                let mut page=crate::excel_manager::ExcelManager::geometry_fixture(gateway,ctx.clone(),tab,false);
                exercise_data_transitions(if tab==1{"excel store"}else{"excel archive"},&ctx,screen,work,&mut page,
                    |p,ui|p.show_page(ui),|p|p.geometry_begin_read(),|p|p.geometry_read_failed());
            }
        }
    }
    #[test]
    fn actual_automatic_message_tabs_preserve_workspace_during_reads(){
        crate::automatic_message_manager::verify_message_editor_perimeters();
        for (screen,left) in data_geometry_dimensions(){
            let work=Rect::from_min_max(egui::pos2(left,80.0),egui::pos2(screen.x-18.0,screen.y-18.0));
            for tab in 1..3{
                let ctx=test_context();
                let gateway:Arc<dyn BandoGateway>=Arc::new(GeometryGateway);
                let mut page=crate::client_manager::ClientManager::geometry_fixture(Arc::clone(&gateway),ctx.clone(),tab,false);
                let roles:&[&str]=if tab==2{&["notice product row"]}else{&[]};
                let recovered=exercise_editor_transitions("automatic messages",&ctx,screen,work,&mut page,
                    |p,ui|p.show_page(ui,Arc::clone(&gateway)),|p|p.geometry_begin_message_read(),
                    |p|p.geometry_message_failed(),roles);
                if tab==2{
                    page.geometry_select_notice();
                    let selected=render(&ctx,screen,work,|ui|page.show_page(ui,Arc::clone(&gateway)));
                    compare_top_slots("notice","selected",&recovered,&selected);
                    compare_primary_origin("notice","selected",&recovered,&selected);
                }
            }
        }
    }
    #[test]
    fn actual_settings_tabs_keep_top_slots_during_account_and_path_reads(){
        // Compare the actual production entrypoints, not just the shared
        // helper in isolation. Title and tab viewport share page origin.
        for scale in [1.0,1.25,1.5]{
            let screen=Vec2::new(1600.0,900.0);
            let work=Rect::from_min_max(egui::pos2(50.0,80.0),egui::pos2(1550.0,880.0));
            let reference=screen_trace_at_scale("products",0,false,screen,work,scale);
            let slots=reference.iter().filter(|(kind,_)|*kind=="top content").map(|(_,rect)|*rect).take(2).collect::<Vec<_>>();
            assert_eq!(slots.len(),2);
            assert!((slots[1].top()-slots[0].bottom()-theme::MANAGEMENT_TITLE_TAB_GAP).abs()<=0.5);
            assert!((first(&reference,"management header exit").top()-slots[1].bottom()-theme::MANAGEMENT_HEADER_CONTENT_GAP).abs()<=0.5);
            for page in ["history","settlement"]{
                let trace=screen_trace_at_scale(page,0,false,screen,work,scale);
                let title=first(&trace,"top content");
                let exit=first(&trace,"management header exit");
                assert!((exit.top()-title.bottom()-theme::MANAGEMENT_HEADER_CONTENT_GAP).abs()<=0.5,
                    "{page}: title-only header exit gap at {scale}");
            }
            for page in ["freight","clients","excel","settings"]{
                let trace=screen_trace_at_scale(page,0,false,screen,work,scale);
                let actual=trace.iter().filter(|(kind,_)|*kind=="top content").map(|(_,rect)|*rect).take(2).collect::<Vec<_>>();
                assert_eq!(actual.len(),2,"{page} header slots");
                assert!((actual[1].top()-actual[0].bottom()-theme::MANAGEMENT_TITLE_TAB_GAP).abs()<=0.5,
                    "{page}: actual title-to-tab gap at {scale}");
                let exit=first(&trace,"management header exit");
                assert!((exit.top()-actual[1].bottom()-theme::MANAGEMENT_HEADER_CONTENT_GAP).abs()<=0.5,
                    "{page}: actual header exit gap at {scale}");
                for (expected,observed) in slots.iter().zip(&actual){
                    for (a,b) in [(expected.left(),observed.left()),(expected.top(),observed.top()),(expected.height(),observed.height())]{
                        assert!((a-b).abs()<=0.5,"{page} common header mismatch {expected:?} {observed:?} at {scale}");
                    }
                }
            }
        }
        for (screen,left) in data_geometry_dimensions(){
            let work=Rect::from_min_max(egui::pos2(left,80.0),egui::pos2(screen.x-18.0,screen.y-18.0));
            for tab in [0,2,5,6]{
                let ctx=test_context();
                let gateway:Arc<dyn BandoGateway>=Arc::new(GeometryGateway);
                let mut page=crate::settings_view::SettingsView::geometry_fixture(Arc::clone(&gateway),ctx.clone(),tab,false);
                let recovered=exercise_editor_transitions("settings",&ctx,screen,work,&mut page,
                    |p,ui|p.show_page(ui,Arc::clone(&gateway)),|p|p.geometry_begin_read(),|p|p.geometry_read_failed(),&[]);
                if tab==2{
                    let account=first(&recovered,"account viewport");
                    assert!((account.height()-10.0*theme::MANAGEMENT_COMPACT_ROW_HEIGHT).abs()<=1.0,
                        "settings accounts: actual ten-row viewport required: {account:?}");
                }
            }
        }
    }
    #[test]
    fn actual_settlement_renders_orders_payments_and_error_recovery(){
        for (screen,left) in data_geometry_dimensions(){
            let work=Rect::from_min_max(egui::pos2(left,80.0),egui::pos2(screen.x-18.0,screen.y-18.0));
            let ctx=test_context();
            let gateway:Arc<dyn BandoGateway>=Arc::new(GeometryGateway);
            let mut page=crate::daily_settlement_manager::DailySettlementManager::geometry_fixture(gateway,ctx.clone(),0,false);
            exercise_editor_transitions("settlement",&ctx,screen,work,&mut page,
                |p,ui|p.show_page(ui),|p|p.geometry_begin_read(),|p|p.geometry_read_failed(),
                &["settlement order row","settlement payment row"]);
        }
    }
    #[test]
    fn actual_reception_sections_and_value_cells_keep_geometry_during_recipient_changes(){
        let card_roles=["source card","source header","message card","message header",
            "review card","review header","recipient card","recipient header",
            "items card","items header","total card","total header","orders card","orders header"];
        let field_roles=["recipient name","recipient address","recipient mobile","recipient phone","recipient note",
            "item product","item quantity","item amount","freight amount"];
        for (screen,_) in data_geometry_dimensions(){
            let ctx=test_context();
            let mut app=crate::BandoEgui::with_layout(crate::layout::LayoutState::default());
            app.gateway=Arc::new(GeometryGateway);
            let draw=|app:&mut crate::BandoEgui|{
                let mut measured=Vec::new();
                for _ in 0..3{
                    TRACE.with(|trace|*trace.borrow_mut()=Some(Vec::new()));
                    crate::ui_test_support::begin_component_geometry();
                    let _=ctx.run(egui::RawInput{screen_rect:Some(Rect::from_min_size(egui::Pos2::ZERO,screen)),
                        ..Default::default()},|ctx|{
                        crate::ui_test_support::begin_component_geometry();
                        app.reception(ctx);
                    });
                    let components=crate::ui_test_support::finish_component_geometry(Rect::from_min_size(egui::Pos2::ZERO,screen));
                    crate::ui_test_support::assert_independent_control_hits(&components,
                        Rect::from_min_size(egui::Pos2::ZERO,screen),"actual reception");
                    crate::ui_test_support::assert_component_roles(&components,&["card"]);
                    measured=TRACE.with(|trace|trace.borrow_mut().take().unwrap());
                }
                measured
            };
            let standby=draw(&mut app);
            app.raw_source="합성 발주원문\n검증 수취인 및 상품".into();
            app.analysis=Some(crate::reception_service::ReceptionAnalysis{
                source_recognition:None,
                recognition:serde_json::json!({"recipients":[
                    {"id":"geometry-r1","name":"짧은 이름","address":"합성 주소","mobile":"010-0000-0000","phone":"","note":"","freightCode":"010","items":[{"id":"geometry-i1","name":"검증 상품","quantity":1}]},
                    {"id":"geometry-r2","name":"긴 합성 수취인 이름과 추가 정보","address":"긴 검증용 합성 주소","mobile":"010-0000-0000","phone":"02-0000-0000","note":"긴 합성 배송 메시지","freightCode":"020","items":[{"id":"geometry-i2","name":"아주 긴 합성 상품명과 옵션 색상","quantity":64}]}
                ]}),
                reference:vec![],client_match:Value::Null,client_candidates:vec![],
                matched_client_name:None,chosen_client_name:None,directory_count:0,linked_spans:vec![]
            });
            let first_recipient=draw(&mut app);
            let total_card=first(&first_recipient,"total card");
            let footer=first(&first_recipient,"order total footer");
            assert!(total_card.bottom() <= screen.y + 0.5,
                "order total leaves the screen: {total_card:?}");
            assert!(footer.bottom() + theme::RECEPTION_PANE_PADDING_Y <= total_card.bottom() + 0.5,
                "order total footer is clipped: {footer:?} in {total_card:?}");
            if screen.x >= 1500.0 && screen.y >= 900.0 {
                let recipient_card=first(&first_recipient,"recipient card");
                let note=first(&first_recipient,"recipient note");
                let viewport=first_recipient.iter().find(|sample|sample.0=="reception section viewport"
                    && recipient_card.contains_rect(sample.1)).expect("recipient body viewport").1;
                assert!(viewport.expand(0.01).contains_rect(note),
                    "all four delivery rows must fit: {note:?} in {viewport:?}");
                assert!(!first_recipient.iter().any(|sample|sample.0=="reception section vertical overflow"
                    && recipient_card.contains_rect(sample.1)),
                    "delivery must not expose a vertical scrollbar at the normal height");
                assert!((recipient_card.height()-theme::RECEPTION_RECIPIENT_SECTION_HEIGHT).abs()<=0.5,
                    "recipient card height drifted: {recipient_card:?}");
                assert!((recipient_card.bottom()-note.bottom()-theme::RECEPTION_PANE_PADDING_Y).abs()<=0.5,
                    "recipient note has excess gap or is clipped: {note:?} in {recipient_card:?}");
                let review=first(&first_recipient,"review card");
                let items=first(&first_recipient,"items card");
                let previous_review=(review.height()+items.height())*0.5;
                let expected=(previous_review*0.85).max(theme::RECEPTION_SECTION_CHROME_HEIGHT.min(previous_review));
                assert!((review.height()-expected).abs()<=0.5,
                    "review must transfer 15% of former height to items: review={review:?}, items={items:?}");
                assert!((total_card.height()-theme::RECEPTION_ORDER_TOTAL_SECTION_HEIGHT).abs()<=0.5);
            }
            app.selected_recipient=1;
            let second_recipient=draw(&mut app);
            app.analysis_pending=true;
            let pending=draw(&mut app);
            let cards=|trace:&[Sample]|card_roles.iter().map(|role|(*role,first(trace,role))).collect::<Vec<_>>();
            let fields=|trace:&[Sample]|field_roles.iter().map(|role|(*role,first(trace,role))).collect::<Vec<_>>();
            assert_layout_rects_invariant(&cards(&standby),&cards(&first_recipient));
            assert_layout_rects_invariant(&cards(&first_recipient),&cards(&second_recipient));
            assert_layout_rects_invariant(&cards(&second_recipient),&cards(&pending));
            assert_layout_rects_invariant(&fields(&first_recipient),&fields(&second_recipient));
            assert_layout_rects_invariant(&fields(&second_recipient),&fields(&pending));
        }
    }
    #[test]
    fn docked_goods_scroll_keeps_card_and_following_slot_fixed(){
        let ctx=test_context();
        let screen=Vec2::new(900.0,700.0);
        let work=Rect::from_min_max(egui::pos2(24.0,24.0),egui::pos2(876.0,676.0));
        let draw=|overflow:bool|render(&ctx,screen,work,|ui|{
            reception_section_with_header(ui,"품목 및 운임",320.0,|_|{},|body|{
                reception_docked_goods_scroll(body,320.0,"goods-regression",true,|items,_rail|{
                    assert_eq!(items.spacing().item_spacing.y,0.0);
                    assert!(items.available_width()+0.5>=theme::RECEPTION_ITEMS_MIN_TABLE_WIDTH+theme::RECEPTION_ITEM_REMOVE_WIDTH);
                    reception_items_header(items,true);
                    items.allocate_exact_size(Vec2::new(200.0,if overflow{900.0}else{20.0}),Sense::hover());
                });
            });
            let (rect,_)=ui.allocate_exact_size(Vec2::new(100.0,20.0),Sense::hover());
            record("after goods",rect);
        });
        let short=draw(false);
        let long=draw(true);
        assert_layout_rects_invariant(
            &[("items card",first(&short,"items card")),("after goods",first(&short,"after goods"))],
            &[("items card",first(&long,"items card")),("after goods",first(&long,"after goods"))]);
    }

    #[test]
    fn docked_goods_table_reserves_rail_with_or_without_scrollbar(){
        let ctx=test_context();
        let screen=Vec2::new(900.0,700.0);
        let work=Rect::from_min_max(egui::pos2(24.0,24.0),egui::pos2(876.0,676.0));
        let mut baseline=None;
        for overflow in [false,true,false]{
            let mut measured=None;
            for _ in 0..12{
                let trace=render(&ctx,screen,work,|ui|{
                    reception_section_with_header(ui,"품목 및 운임",320.0,|_|{},|body|{
                        let body_rect=body.available_rect_before_wrap();
                        let rail_width=crate::scrollbar::management_table_scroll_style().allocated_width();
                        reception_docked_goods_scroll(body,320.0,"goods-width-regression",true,|items,rail|{
                            let top=items.cursor().top();
                            let left=items.cursor().left();
                            let width=items.available_width();
                            crate::table::inline(items,crate::table::InlineHeader::ReceptionDocked{editable:true,rail},|items|{
                                items.allocate_exact_size(Vec2::new(200.0,42.0),Sense::hover());
                            });
                            let header=Rect::from_min_size(egui::pos2(left,top),Vec2::new(width,32.0));
                            items.allocate_exact_size(Vec2::new(200.0,if overflow{900.0}else{20.0}),Sense::hover());
                            measured=Some((body_rect,header,rail_width));
                        });
                    });
                });
                let (body,header,rail)=measured.unwrap();
                let blank=first(&trace,"reception rail header");
                let frame=first(&trace,"reception table perimeter");
                let separator=first(&trace,"reception rail separator");
                assert!((blank.left()-header.right()).abs()<=0.5);
                assert!((blank.width()-rail).abs()<=0.5);
                assert!((blank.right()-body.right()).abs()<=0.5);
                assert!((frame.right()-body.right()).abs()<=0.5);
                assert!((separator.center().x-blank.left()).abs()<=0.5);
                assert!((blank.top()-header.top()).abs()<=0.5);
                assert!((blank.bottom()-header.bottom()).abs()<=0.5);
            }
            let (body,header,rail)=measured.expect("goods header not rendered");
            assert!((header.left()-body.left()).abs()<=0.5);
            let expected=body.right()-rail;
            assert!((header.right()-expected).abs()<=1.0,
                "reserved rail mismatch: overflow={overflow}, body={body:?}, header={header:?}, rail={rail}");
            if let Some(previous)=baseline{
                assert_layout_rects_invariant(&[("goods table header",previous)],&[("goods table header",header)]);
            }else{
                baseline=Some(header);
            }
        }
    }

    #[test]
    fn goods_viewport_reserves_fixed_parent_height_even_with_oversized_content(){
        let ctx=test_context();
        let screen=Vec2::new(900.0,700.0);
        let work=Rect::from_min_max(egui::pos2(24.0,24.0),egui::pos2(876.0,676.0));
        let draw=|overflow:bool|render(&ctx,screen,work,|ui|{
            reception_section_with_header(ui,"품목 및 운임",320.0,|_|{},|body|{
                body.spacing_mut().item_spacing.y=0.0;
                reception_goods_viewport(body,docked_section_body_height(320.0),|child|{
                    child.allocate_exact_size(Vec2::new(200.0,if overflow{900.0}else{20.0}),Sense::hover());
                });
            });
            let (rect,_)=ui.allocate_exact_size(Vec2::new(100.0,20.0),Sense::hover());
            record("after goods",rect);
        });
        let short=draw(false);
        let long=draw(true);
        assert_layout_rects_invariant(
            &[("items card",first(&short,"items card")),("after goods",first(&short,"after goods"))],
            &[("items card",first(&long,"items card")),("after goods",first(&long,"after goods"))]);
    }
    #[test]
    fn reception_document_viewport_reserves_equal_border_and_padding(){
        let rect=Rect::from_min_size(egui::pos2(12.0,24.0),Vec2::new(200.0,100.0));
        let inner=crate::card::reception_document_inner_rect(rect).unwrap();
        assert_eq!(inner,rect.shrink(theme::SPACE_4+theme::FRAME_STROKE_WIDTH));
        assert_eq!(inner.left()-rect.left(),5.0);
        assert_eq!(inner.top()-rect.top(),5.0);
        assert_eq!(rect.right()-inner.right(),5.0);
        assert_eq!(rect.bottom()-inner.bottom(),5.0);
        assert!(crate::card::reception_document_inner_rect(
            Rect::from_min_size(rect.min,Vec2::new(200.0,10.0))).is_none());
        let source=include_str!("main.rs");
        assert_eq!(source.matches("crate::card::reception_document_viewport(").count(),5);
        assert!(!source.contains("crate::card::source_document_frame()"));
        assert!(!source.contains("crate::card::paint_source_document_surface("));
        let manual=include_str!("manual_workspace.rs");
        let manual_render=manual.split("mod manual_assignment_gesture_tests{").next().unwrap();
        assert_eq!(manual_render.matches("crate::card::reception_document_viewport(").count(),1);
        assert!(!manual_render.contains("crate::card::source_document_frame()"));
        assert!(!manual_render.contains("crate::card::paint_source_document_surface("));
    }

    #[test]
    fn reception_section_divider_keeps_8pt_to_visible_document_frame(){
        let ctx=test_context();
        let screen=Vec2::new(900.0,700.0);
        let work=Rect::from_min_max(egui::pos2(24.0,24.0),egui::pos2(876.0,676.0));
        let trace=render(&ctx,screen,work,|ui|{
            reception_section_with_header(ui,"발주 원문",320.0,|_|{},|body|{
                let (rect,_)=body.allocate_exact_size(
                    Vec2::new(body.available_width(),90.0),Sense::hover());
                let _=crate::card::reception_document_viewport(body,rect,
                    "regression-document","regression-document-scroll",|_|{});
                record("visible document frame",rect);
            });
        });
        let header=first(&trace,"source header");
        let divider=first(&trace,"source divider");
        let document=first(&trace,"visible document frame");
        let card=first(&trace,"source card");
        let header_top=header.top()-card.top();
        let top_gap=divider.top()-header.bottom();
        let bottom_gap=document.top()-divider.bottom();
        assert!((header_top-8.0).abs()<=0.5,
            "card-to-header clearance drifted: {header_top:.2}pt");
        assert!((top_gap-8.0).abs()<=0.5,
            "header-row-to-divider clearance drifted: {top_gap:.2}pt");
        assert!((bottom_gap-8.0).abs()<=0.5,
            "divider-to-visible-document-frame clearance drifted: {bottom_gap:.2}pt");
        let expected_chrome=theme::RECEPTION_PANE_PADDING_Y
            +theme::RECEPTION_PANE_PADDING_Y
            +theme::SECTION_HEADER_HEIGHT
            +17.0;
        assert!((docked_section_body_height(320.0)-(320.0-expected_chrome)).abs()<=0.5,
            "fixed-height body calculator does not reserve both divider gaps");
    }

    #[test]
    fn reception_card_uses_equal_eight_point_vertical_insets(){
        let ctx=test_context();
        let screen=Vec2::new(900.0,700.0);
        let work=Rect::from_min_max(egui::pos2(24.0,24.0),egui::pos2(876.0,676.0));
        let trace=render(&ctx,screen,work,|ui|{
            reception_section_with_header(ui,"발주 원문",280.0,|_|{},|body|{
                body.spacing_mut().item_spacing.y=0.0;
                let (rect,_)=body.allocate_exact_size(
                    Vec2::new(body.available_width(),docked_section_body_height(280.0)),Sense::hover());
                record("full reception body",rect);
            });
        });
        let card=first(&trace,"source card");
        let header=first(&trace,"source header");
        let body=first(&trace,"full reception body");
        assert!((header.top()-card.top()-8.0).abs()<=0.5);
        assert!((card.bottom()-body.bottom()-8.0).abs()<=0.5,
            "card bottom inset drifted: card={card:?}, body={body:?}");
        assert!((card.height()-280.0).abs()<=0.5);
    }

    #[test]
    fn reception_client_and_footer_share_visible_divider_clearance(){
        let ctx=test_context();
        let screen=Vec2::new(900.0,700.0);
        let work=Rect::from_min_max(egui::pos2(24.0,24.0),egui::pos2(876.0,676.0));
        let trace=render(&ctx,screen,work,|ui|{
            reception_section_with_header(ui,"발주 원문",280.0,|_|{},|body|{
                body.spacing_mut().item_spacing.y=0.0;
                let (rect,_)=body.allocate_exact_size(Vec2::new(body.available_width(),150.0),Sense::hover());
                let client=crate::ui_layout::reception_source_client_rect(rect);
                record("visible client card",client);
            });
            reception_section_with_header(ui,"복사용 자동 메시지",280.0,|_|{},|body|{
                body.spacing_mut().item_spacing.y=0.0;
                let (rect,_)=body.allocate_exact_size(Vec2::new(body.available_width(),90.0),Sense::hover());
                record("message canvas",rect);
                let _=crate::card::reception_document_viewport(body,rect,"footer-test","footer-scroll",|_|{});
                crate::ui_layout::reception_message_footer_gap(body);
                let (actions,_)=body.allocate_exact_size(Vec2::new(body.available_width(),theme::ACTION_STANDARD_HEIGHT),Sense::hover());
                record("message actions",actions);
            });
        });
        let divider=first(&trace,"source divider");
        let client=first(&trace,"visible client card");
        let canvas=first(&trace,"message canvas");
        let actions=first(&trace,"message actions");
        assert!((client.top()-divider.bottom()-theme::RECEPTION_SECTION_DIVIDER_GAP).abs()<0.5);
        assert!((actions.top()-canvas.bottom()-theme::RECEPTION_MESSAGE_ACTION_GAP).abs()<0.5);
    }

    #[test]
    fn actual_master_card_boundary_survives_loading_to_empty_transition(){
        let screen=Vec2::new(1920.0,1080.0);
        let work=Rect::from_min_max(egui::pos2(380.0,80.0),egui::pos2(1902.0,1062.0));
        for name in ["freight","history","products","clients","excel"]{
            let before=screen_trace(name,0,false,screen,work);
            let after=screen_trace(name,0,true,screen,work);
            let a=first(&before,"master card");
            let b=first(&after,"master card");
            assert_layout_rects_invariant(&[(name,a)],&[(name,b)]);
        }
    }
}

#[cfg(test)]
mod structural_divider_contract_tests {
    use super::*;

    #[test]
    fn structural_divider_counts_implicit_spacing_only_once(){
        for spacing in [0.0,8.0,12.0] {
            let ctx=egui::Context::default();
            let _=ctx.run(egui::RawInput::default(),|ctx|{
                egui::CentralPanel::default().show(ctx,|ui|{
                    ui.spacing_mut().item_spacing.y=spacing;
                    let (before,_)=ui.allocate_exact_size(Vec2::new(100.0,24.0),Sense::hover());
                    let strip=section_divider(ui);
                    let (after,_)=ui.allocate_exact_size(Vec2::new(100.0,24.0),Sense::hover());
                    let rule_top=strip.top()+theme::SECTION_DIVIDER_GAP-spacing;
                    let rule_bottom=rule_top+theme::SOFT_DIVIDER_WIDTH;
                    assert!((rule_top-before.bottom()-12.0).abs()<=0.5);
                    assert!((after.top()-rule_bottom-12.0).abs()<=0.5);
                });
            });
        }
    }

    /// Compact record rows and fixed footer/menu boundaries are not sections.
    /// New raw-divider calls must be reviewed instead of silently adding a
    /// screen-local structural gap. This is a lexical gate, not a Rust parser.
    #[test]
    fn production_has_no_unreviewed_compact_divider_calls(){
        let allowed:&[(&str,usize)]=&[
            ("main.rs",1), // repeated shipment rows
            ("settings_view.rs",1), // repeated account records
            ("automatic_message_manager.rs",1), // fixed footer
            ("order_history_detail.rs",1), // repeated payment records
            ("freight_manager.rs",1), // compact context menu
            ("category_dropdown.rs",2), // compact menu
            ("navigation.rs",1), // compact calendar header/grid boundary
        ];
        let root=std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut violations=Vec::new();
        for entry in std::fs::read_dir(root).unwrap(){
            let path=entry.unwrap().path();
            if path.extension().and_then(|s|s.to_str())!=Some("rs"){continue;}
            let name=path.file_name().unwrap().to_str().unwrap();
            if name=="theme.rs"{continue;}
            let source=std::fs::read_to_string(&path).unwrap();
            if source.starts_with("#![cfg(test)]"){continue;}
            let production=production_source_for_contract(&source);
            let count=production.lines().filter(|line|!line.trim_start().starts_with("//"))
                .filter(|line|!(name=="ui_primitives.rs"&&line.trim_start().starts_with("pub fn soft_divider(")))
                .map(|line|line.matches("soft_divider(").count()).sum::<usize>();
            let limit=allowed.iter().find(|(file,_)|*file==name).map(|(_,n)|*n).unwrap_or(0);
            if count>limit{violations.push(format!("{name}: {count} compact dividers, reviewed maximum {limit}"));}
            for (line_no,line) in production.lines().enumerate(){
                if line.trim_start().starts_with("//"){continue;}
                if (line.contains("theme::soft_rule(")
                    && !(name=="ui_primitives.rs"&&line.trim()=="theme::soft_rule(ui);"))
                    ||line.contains("theme::divider(")||line.contains(".separator("){
                    violations.push(format!("{name}:{}: raw divider bypass",line_no+1));
                }
            }
        }
        assert!(violations.is_empty(),"structural divider bypass:\n{}",violations.join("\n"));
    }
}

#[cfg(test)]
mod shared_composite_control_contract_tests{
    #[test]
    fn migrated_composite_controls_use_their_shared_owners(){
        let reception=include_str!("composite_reception.rs");
        let item=reception.split("fn reception_item_row_inner(").nth(1).unwrap()
            .split("pub(crate) fn reception_freight_table_row(").next().unwrap();
        let freight=reception.split("pub(crate) fn reception_freight_table_row(").nth(1).unwrap()
            .split("const RECEPTION_CARRIER_LABEL").next().unwrap();
        assert!(item.contains("crate::button::remove_at("));
        assert_eq!(item.matches("crate::table::editable_cell_hit(").count(),3);
        assert!(item.contains("crate::table::reception_item_value("));
        assert!(item.contains("crate::checkbox::management_table_checkbox("));
        let (paths,hit_owner)=freight.split_once("fn reception_freight_amount_hit(").unwrap();
        assert_eq!(paths.matches("reception_item_row_inner(ui,").count(),2);
        assert_eq!(paths.matches("reception_freight_amount_hit(ui,").count(),2);
        assert!(!paths.contains("crate::table::editable_cell_hit("));
        assert_eq!(hit_owner.matches("crate::table::editable_cell_hit(").count(),1);
        let table=include_str!("table/mod.rs");
        let value=table.split("pub(crate) fn reception_item_value(").nth(1).unwrap()
            .split("pub(crate) fn reception_items_header(").next().unwrap();
        assert!(value.contains("paint_editable_cell_text("));
        assert!(!reception.contains("let action=ui.interact(hit,ui.make_persistent_id((\"item-remove\""));
        let models=include_str!("model_group_manager.rs");
        assert!(models.contains("crate::table::registry_table("));
        assert!(models.contains("crate::table::registry_cell("));
        assert!(!models.contains("crate::card::selectable_list_row("));
        let board=include_str!("workflow_board_ui.rs");
        let workflow=include_str!("composite_workflow.rs");
        assert!(board.contains("crate::composite_workflow::workflow_header("));
        assert!(workflow.contains("crate::button::disclosure_preview_at("));
        assert!(include_str!("order_history_manager.rs").contains("crate::button::disclosure_at("));
        assert!(include_str!("composite_workflow.rs").contains("highlight::Geometry::Shipment"));
    }
}

#[cfg(test)]
mod inline_labeled_form_contract_tests{
    /// Explicitly approved presentation-only field labels. Editable form
    /// captions must go through the shared horizontal row instead.
    #[test]
    fn raw_field_labels_are_limited_to_readonly_presentation(){
        fn scan(root:&std::path::Path,dir:&std::path::Path,violations:&mut Vec<String>){
            for entry in std::fs::read_dir(dir).expect("read egui source directory"){
                let path=entry.expect("source entry").path();
                if path.is_dir(){scan(root,&path,violations);continue;}
                if path.extension().and_then(|v|v.to_str())!=Some("rs"){continue;}
                let name=path.strip_prefix(root).unwrap().to_string_lossy().replace('\\',"/");
                if name.ends_with("regression_tests.rs")||name=="ui_regressions.rs"||name=="ui_test_support.rs"{continue;}
                let source=std::fs::read_to_string(&path).unwrap();
                if source.starts_with("#![cfg(test)]"){continue;}
                if !source.contains("field_label("){continue;}
                let production=crate::ui_test_support::production_source_for_contract(&source);
                let mut compact=production.split_whitespace().collect::<String>()
                    .replace(".label(crate::typography::field_label(",".label(typography::field_label(");
                let allowed:&[&str]=match name.as_str(){
                    "main.rs"=>&["history.label(typography::field_label(\"수정전\"));",
                        "history.label(typography::field_label(\"수정후\"));"],
                    "settings_help.rs"=>&["ui.label(typography::field_label(\"언제사용하나요?\"));",
                        "ui.label(typography::field_label(\"사용방법\"));",
                        "ui.label(typography::field_label(\"사용하면어떻게되나요?\"));",
                        "ui.label(typography::field_label(\"알아둘점\"));"],
                    "popup/mod.rs"=>&["self.ui.label(typography::field_label(label));self.ui.label(typography::body(value));"],
                    "daily_settlement_manager.rs"=>&["line.label(typography::field_label(label));"],
                    "product_excel_ui.rs"=>&["counts.label(typography::field_label(&format!(\"{title}{value}건\")"],
                    "freight_manager.rs"=>&["bulk.label(typography::field_label(&format!(\"{}개선택\",selected.len()"],
                    "product_manager.rs"=>&["line.label(typography::field_label(\"원\"));"],
                    _=>&[],
                };
                for token in allowed{compact=compact.replacen(token,"",1);}
                if compact.contains(".label(typography::field_label("){
                    violations.push(name);
                }
            }
        }
        let root=std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut violations=Vec::new();
        scan(&root,&root,&mut violations);
        assert!(violations.is_empty(),"use the common inline form row instead of raw editable labels: {violations:?}");
    }
    #[test]
    fn shared_text_form_controls_stay_beside_labels_at_different_widths(){
        use eframe::egui;
        for width in [250.0,720.0]{
            let ctx=crate::ui_test_support::test_context();
            let screen=egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(width,400.0));
            let mut value=String::new();
            crate::ui_test_support::begin_component_geometry();
            let output=ctx.run(egui::RawInput{screen_rect:Some(screen),..Default::default()},|ctx|{
                egui::CentralPanel::default().show(ctx,|ui|{
                    crate::popup::modal_form_row_spacing(ui);
                    let captions=["브랜드명","그룹 이름"];
                    let preferred=crate::popup::measured_form_label_width(ui.ctx(),captions,false);
                    crate::popup::measured_form_grid(ui,preferred,60.0,|ui|{
                        crate::popup::modal_compact_text_field(ui,captions[0],&mut value,"");
                        crate::popup::modal_named_text_field(ui,captions[1],&mut value,"",true);
                    });
                });
            });
            let trace=crate::ui_test_support::finish_component_geometry(screen);
            let inputs=trace.iter().filter(|s|s.role=="input").map(|s|s.rect).collect::<Vec<_>>();
            assert_eq!(inputs.len(),2);
            for (label,input) in ["브랜드명","그룹 이름"].into_iter().zip(inputs.iter()){
                let ink=crate::ui_test_support::painted_text_rects(&output,label)[0].0;
                assert!(ink.right()<=input.left()+0.5);
                assert!((ink.center().y-input.center().y).abs()<=3.0);
                assert!((input.height()-crate::theme::INPUT_HEIGHT).abs()<0.5);
            }
            assert!((inputs[0].left()-inputs[1].left()).abs()<0.5);
        }
    }
    #[test]
    fn editor_forms_use_common_inline_label_layout(){
        let popup=include_str!("popup/mod.rs");
        for (start,end) in [("fn modal_compact_text_field(","fn modal_named_text_field("),
            ("fn modal_named_text_field(","enum ManagementMenuRole")]{
            let section=popup.split(start).nth(1).unwrap().split(end).next().unwrap();
            assert!(section.contains("modal_labeled_row("));
            assert!(!section.contains(".label(typography::field_label("));
        }
        for source in [include_str!("brand_manager.rs"),include_str!("alias_manager.rs"),
            include_str!("automatic_message_manager.rs")]{
            let production=crate::ui_test_support::production_source_for_contract(source);
            assert!(!production.contains(".label(typography::field_label("));
        }
        let settings=include_str!("settings_view.rs");
        let layout=include_str!("settings_layout.rs");
        // Verify the actual delegated role and its common owners, not the
        // obsolete requirement that each caller spells the raw row API.
        fn has_settings_row_contract(settings:&str,layout:&str)->bool{
            for (start,end,entry) in [
                ("fn edit_input_width<'a>(","fn card_section(",
                    "settings_layout::form_text_controls(ui,label,row_role,role,&mut current,false)"),
                ("fn directory_picker<'a>(","fn channel_location_controls(",
                    "settings_layout::form_selection_controls(ui,label,row_role,FormSelectionRole::Directory,caption,&mut selected,choices)"),
            ]{
                let Some((_,tail))=settings.split_once(start)else{return false;};
                let Some((section,_))=tail.split_once(end)else{return false;};
                if section.matches(entry).count()!=1
                    ||section.contains("row_role.render(")
                    ||section.contains(".label(typography::field_label(")
                    ||section.contains("modal_labeled_row")||section.contains("modal_grid_row"){return false;}
            }
            let Some((_,tail))=layout.split_once("impl FieldRow{")else{return false;};
            let Some((owners,_))=tail.split_once("enum InputAction")else{return false;};
            for (start,end) in [("fn form_text_controls<'a>(","enum FormSelectionRole"),
                ("fn form_selection_controls<'a,'label>(","fn form_money_sentence_controls")]{
                let Some((_,tail))=owners.split_once(start)else{return false;};
                let Some((section,_))=tail.split_once(end)else{return false;};
                if section.matches("row.render(ui,label,60.0,|line|{").count()!=1
                    ||section.contains(".label(typography::field_label(")
                    ||section.contains("modal_labeled_row")||section.contains("modal_grid_row"){return false;}
            }
            let Some((owner,_))=owners.split_once("enum FormTextRole")else{return false;};
            let compact=owner.split_whitespace().collect::<String>();
            compact.contains("Self::Editor=>crate::popup::modal_grid_row(ui,label,control),")
                &&compact.contains("Self::WidePage=>crate::popup::measured_labeled_row(ui,label,minimum_control_width,control),")
                &&!compact.contains(".label(")
        }
        assert!(has_settings_row_contract(settings,layout),"settings field role/owner contract");
        for (from,to) in [
            ("Self::Editor=>crate::popup::modal_grid_row(ui,label,control),",
                "Self::Editor=>control(ui),"),
            ("crate::popup::measured_labeled_row(ui,label,minimum_control_width,control)",
                "control(ui)"),
        ]{
            let changed=layout.replacen(from,to,1);
            assert_ne!(changed,layout,"missing field role negative fixture");
            assert!(!has_settings_row_contract(settings,&changed),"accepted field role bypass: {to}");
        }
        for entry in [
            "settings_layout::form_text_controls(ui,label,row_role,role,&mut current,false)",
            "settings_layout::form_selection_controls(ui,label,row_role,FormSelectionRole::Directory,caption,&mut selected,choices)",
        ]{
            let changed=settings.replacen(entry,"ui.scope(|line|{line.label(label);})",1);
            assert_ne!(changed,settings);
            assert!(!has_settings_row_contract(&changed,layout),"accepted caller-local row bypass");
        }
        let changed=layout.replacen("row.render(ui,label,60.0,|line|{","ui.scope(|line|{",1);
        assert_ne!(changed,layout);
        assert!(!has_settings_row_contract(settings,&changed),"accepted shared field owner bypass");
        let section=settings.split_once("fn scale_selector(").expect("settings scale contract start").1
            .split_once("fn show_accounts(").expect("settings scale contract end").0;
        assert!(section.contains("modal_labeled_row"));
        assert!(!section.contains(".label(typography::field_label("));
    }
}

#[cfg(test)]
mod shared_composite_layout_contract_tests{
    use super::*;
    #[test]
    fn migrated_screens_route_geometry_through_shared_owners(){
        let client=include_str!("client_manager.rs");
        let category=include_str!("category_manager.rs");
        assert!(client.contains("crate::ui_layout::management_toolbar_pair("));
        assert!(category.contains("crate::ui_layout::management_toolbar_pair("));
        for source in [include_str!("product_manager.rs"),include_str!("freight_manager.rs"),
            include_str!("excel_manager.rs"),include_str!("order_history_manager.rs")]{
            assert!(source.contains("crate::ui_layout::management_toolbar_slot("));
        }
        let table=include_str!("table/mod.rs");
        for (source,entry) in [
            (include_str!("product_manager.rs"),"product_variant_cell"),
            (include_str!("product_manager.rs"),"worksheet_money_cell"),
            (include_str!("product_manager.rs"),"product_link_cell"),
            (include_str!("excel_manager.rs"),"export_history_action_cell"),
            (include_str!("order_history_manager.rs"),"history_order_action_cell"),
            (include_str!("order_history_manager.rs"),"history_shipment_action_cell"),
        ]{
            assert!(source.contains(&format!("crate::table::{entry}(")));
            let owner=table.split(&format!("fn {entry}<")).nth(1).unwrap().split("\n}").next().unwrap();
            assert!(owner.contains("control_cell("));
        }
        // Freight registry migrated to the common registry table/cell owners.
        let freight=include_str!("freight_manager.rs");
        assert!(freight.contains("crate::table::registry_table("));
        assert!(freight.contains("crate::table::registry_cell("));
        assert!(client.contains("crate::popup::modal_form_pair("));
        assert!(include_str!("automatic_message_manager.rs").contains("crate::ui_layout::workspace_pane("));
        assert!(include_str!("manual_workspace.rs").contains("crate::ui_layout::workspace_pane("));
        assert!(include_str!("workflow_board_ui.rs").contains("crate::card::workflow_group_card("));
        assert!(include_str!("excel_manager.rs").contains("crate::navigation::excel_export_date_controls("));
        assert!(!include_str!("excel_manager.rs").contains("order_history_manager::excel_export_date_controls("));
        assert!(include_str!("table/mod.rs").contains("crate::popup::TagChip::new("));
        assert!(include_str!("review_panel.rs").contains("crate::button::collapsing_header("));
    }
    #[test]
    fn toolbar_pair_uses_one_band_or_two_without_overlap(){
        use crate::ui_layout::{ToolbarRole,ToolbarPart};
        for (role,threshold,narrow_actions_first) in [
            (ToolbarRole::Client,theme::MANAGEMENT_CLIENT_TOOLBAR_STACK_WIDTH,false),
            (ToolbarRole::Category,theme::CATALOG_MAP_TOOLBAR_STACK_WIDTH+theme::INPUT_HEIGHT*3.0+theme::SPACE_12,true),
            (ToolbarRole::FilePath,theme::MANAGEMENT_EXCEL_TOOLBAR_ACTIONS_WIDTH+theme::MANAGEMENT_SEARCH_MIN_WIDTH+theme::SPACE_12,false),
        ]{
        for width in [threshold-80.0,threshold+160.0]{
            let ctx=crate::ui_test_support::test_context();
            let screen=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(width,400.0));
            let mut slots=Vec::new();
            let _=ctx.run(egui::RawInput{screen_rect:Some(screen),..Default::default()},|ctx|{
                egui::CentralPanel::default().show(ctx,|ui|{
                    crate::ui_layout::management_toolbar_pair(ui,role,|slot,part|{
                        slots.push((part,slot.max_rect()));
                        slot.allocate_space(Vec2::new(10.0,crate::theme::INPUT_HEIGHT));
                    });
                });
            });
            assert_eq!(slots.len(),2);
            let first=slots[0].1;
            let second=slots[1].1;
            assert!(!first.intersect(second).is_positive());
            assert!((first.height()-theme::INPUT_HEIGHT).abs()<0.5);
            assert!((second.height()-theme::INPUT_HEIGHT).abs()<0.5);
            if width<threshold{
                assert_eq!(matches!(slots[0].0,ToolbarPart::Actions),narrow_actions_first);
                assert!(second.top()>=first.bottom()+theme::SPACE_8-0.5);
                assert!((first.right()-second.right()).abs()<0.5);
            }else{
                assert!(matches!(slots[0].0,ToolbarPart::Search));
                assert!((first.center().y-second.center().y).abs()<0.5);
                assert!(second.left()>=first.right()+theme::SPACE_12-0.5);
            }
        }
        }
    }
    #[test]
    fn compact_date_rows_and_price_cells_keep_approved_geometry(){
        let ctx=crate::ui_test_support::test_context();
        let _=ctx.run(egui::RawInput::default(),|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                let (first,second)=crate::navigation::compact_date_range_rows(ui,390.0,350.0);
                assert!((first.right()-second.right()).abs()<0.5);
                assert!((second.top()-first.bottom()-theme::SPACE_8).abs()<0.5);
                let cell=Rect::from_min_size(egui::pos2(20.0,100.0),Vec2::new(theme::PRODUCT_TABLE_PRICE_WIDTH,42.0));
                let (editor,clip)=crate::table::money_editor_rects(cell,ui.clip_rect());
                assert_eq!(editor.width(),theme::WORKSHEET_MONEY_EDITOR_WIDTH);
                assert_eq!(editor.height(),36.0);
                assert_eq!(editor.center(),cell.center());
                assert_eq!(clip,cell.intersect(ui.clip_rect()));
                let freight=Rect::from_min_size(cell.min,Vec2::new(140.0,42.0));
                let (fee,fee_clip)=crate::table::money_editor_rects(freight,ui.clip_rect());
                assert_eq!(fee.size(),editor.size());
                assert_eq!(fee.center(),freight.center());
                assert_eq!(fee.left()-freight.left(),4.0);
                assert_eq!(freight.right()-fee.right(),4.0);
                assert_eq!(fee_clip,freight.intersect(ui.clip_rect()));
            });
        });
    }
}


// Transient feedback is not document data. Screen-local inline labels must
// not allocate new rows for validation/error/notice signals. Permanent
// labels, explicit decision-dialog bodies and actual review/data rows remain
// outside this lexical check; their geometry requires rendered transitions.
#[cfg(test)]
mod notice_no_reflow_contract_tests {
    use regex::Regex;
    use std::path::Path;

    fn violations(file:&str,source:&str)->Vec<String>{
        let direct=Regex::new(r"\.\s*label\s*\(\s*(?:(?:crate\s*::\s*)?typography\s*::\s*(?:caption|body|status)\s*\(\s*)?&?\s*(?:self\s*\.\s*)?(?:[A-Za-z_][A-Za-z_0-9]*_)?(?:notice|error)\b").unwrap();
        let constructor=Regex::new(r"Label\s*::\s*new\s*\(\s*(?:typography\s*::\s*(?:caption|body|status)\s*\(\s*)?&?\s*(?:self\s*\.\s*)?(?:[A-Za-z_][A-Za-z_0-9]*_)?(?:notice|error)\b").unwrap();
        let input_hint=Regex::new(r"\bif\s+[^{};\n]*(?:alias_input|tag_input|search_tag_input|draft_input)\b[^{};\n]*\{\s*[A-Za-z_][A-Za-z_0-9]*\s*\.\s*label\s*\(").unwrap();
        // Recognize literal feedback and named guidance as well as error variables.
        // Deliberately do not prohibit review_detail: issue cards are business data.
        let transient_caption=Regex::new(r#"(?:\.\s*label|Label\s*::\s*new)\s*\(\s*typography\s*::\s*(?:caption|body|status)\s*\(\s*(?:crate\s*::\s*review_panel\s*::\s*MODEL_RESOLUTION_GUIDANCE|"(?:현재 주문은 조회만 가능합니다|배송 묶음 변경 내용을 저장하는 중입니다)|&?\s*format!\s*\(\s*"이전 대표색상:)"#).unwrap();
        let mut hits=Vec::new();
        for rule in [&direct,&constructor,&input_hint,&transient_caption]{
            for m in rule.find_iter(source){
                let line=source[..m.start()].bytes().filter(|&b|b==b'\n').count()+1;
                let line_start=source[..m.start()].rfind('\n').map_or(0,|i|i+1);
                if source[line_start..m.start()].trim_start().starts_with("//"){continue;}
                hits.push(format!("{file}:{line}: transient notice allocates an inline widget; use floating_notice or a stable overlay"));
            }
        }
        hits.sort();hits.dedup();hits
    }

    fn scan(root:&Path,path:&Path,hits:&mut Vec<String>){
        for entry in std::fs::read_dir(path).expect("read egui production sources"){
            let p=entry.expect("source entry").path();
            if p.is_dir(){scan(root,&p,hits);continue;}
            if p.extension().and_then(|v|v.to_str())!=Some("rs"){continue;}
            let name=p.strip_prefix(root).unwrap().to_string_lossy().replace('\\',"/");
            if name.ends_with("regression_tests.rs")||name=="ui_regressions.rs"||name=="ui_test_support.rs"{continue;}
            let source=std::fs::read_to_string(&p).expect("read Rust source");
            if source.starts_with("#![cfg(test)]"){continue;}
            let production=crate::ui_test_support::production_source_for_contract(&source);
            hits.extend(violations(&name,&production));
        }
    }

    #[test]
    fn guard_detects_direct_feedback_and_multiline_input_hint(){
        for bad in [
            "if let Some(notice)=self.alias_notice.as_deref(){body.label(typography::caption(notice));}",
            "if let Some(error)=self.error.as_deref(){body.label(typography::caption(error));}",
            "ui.add(egui::Label::new(typography::body(save_error)));",
            "if !self.alias_input.trim().is_empty(){\n body.label(typography::caption(\"hint\"));\n}",
            "if applying { ui.label(typography::caption(\"배송 묶음 변경 내용을 저장하는 중입니다.\")); }",
            "ui.add(egui::Label::new(typography::caption(crate::review_panel::MODEL_RESOLUTION_GUIDANCE)).wrap());",
            "body.label(typography::caption(&format!(\"이전 대표색상: {}\", color)));",
        ]{assert!(!violations("synthetic.rs",bad).is_empty(),"missed: {bad}");}
        for good in [
            "crate::floating_notice::sync(ctx,signal,source,tone,error);",
            "body.label(typography::field_label(\"검색 별칭\"));",
            "for row in review_data { body.label(typography::body(row)); }",
        ]{assert!(violations("synthetic.rs",good).is_empty(),"false positive: {good}");}
    }

    #[test]
    fn production_screens_reject_direct_inline_transient_notices(){
        let root=Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut hits=Vec::new();
        scan(&root,&root,&mut hits);
        hits.sort();
        assert!(hits.is_empty(),"UI notice reflow violations:\n{}",hits.join("\n"));
    }
}


// Validate rendered glyph colors, not merely the presence of a color token.
// The literal approved value is deliberately independent of production code.
#[cfg(test)]
mod shared_placeholder_color_contract_tests{
    use super::*;
    use crate::dropdown::{DropdownCaption,ManagementSearchChoice};
    use egui::Color32;
    const APPROVED:Color32=Color32::from_rgb(96,96,96);
    const HINT:&str="Select or enter";
    const VALUE:&str="2026-11-27";

    fn colors(output:&egui::FullOutput,label:&str)->Vec<Color32>{
        fn visit(shape:&egui::Shape,label:&str,found:&mut Vec<Color32>){
            match shape{
                egui::Shape::Text(text) if text.galley.text()==label=>{
                    for section in &text.galley.job.sections{
                        let ink=section.format.color;
                        found.push(text.override_text_color.unwrap_or(
                            if ink==Color32::PLACEHOLDER{text.fallback_color}else{ink}
                        ));
                    }
                }
                egui::Shape::Vec(shapes)=>for shape in shapes{visit(shape,label,found);},
                _=>{}
            }
        }
        let mut found=Vec::new();
        for shape in &output.shapes{visit(&shape.shape,label,&mut found);}
        found
    }

    fn assert_color(output:&egui::FullOutput,label:&str,expected:Color32){
        let actual=colors(output,label);
        assert!(!actual.is_empty(),"caption not rendered: {label}");
        assert!(actual.iter().all(|ink|*ink==expected),
            "{label}: expected {expected:?}, got {actual:?}");
    }

    fn render(ctx:&egui::Context,pointer:Option<egui::Pos2>,
        mut draw:impl FnMut(&mut Ui)->egui::Response
    )->(egui::FullOutput,egui::Response){
        let mut response=None;
        let output=ctx.run(egui::RawInput{
            screen_rect:Some(Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(800.0,500.0))),
            events:pointer.into_iter().map(egui::Event::PointerMoved).collect(),
            ..Default::default()
        },|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                ui.set_width(440.0);
                response=Some(draw(ui));
            });
        });
        (output,response.expect("control rendered"))
    }

    #[test]
    fn actual_input_hints_keep_approved_ink_when_empty_hovered_and_focused(){
        assert_eq!(theme::text_ink(theme::TextRole::Value,theme::TextState::Placeholder),APPROVED);
        for kind in 0..4{
            let ctx=test_context();
            let mut value=String::new();
            let draw=|ui:&mut Ui,value:&mut String|match kind{
                0=>crate::input::flexible_text_field(ui,value,240.0,HINT),
                1=>crate::input::management_search_field(ui,value,240.0,HINT),
                2=>crate::input::management_date_text_field(ui,value,240.0,36.0,HINT),
                _=>crate::input::multiline_text_field(ui,value,true,240.0,2,Some(HINT)),
            };
            let (output,field)=render(&ctx,None,|ui|draw(ui,&mut value));
            assert_color(&output,HINT,APPROVED);
            assert!(value.is_empty(),"placeholder became input data");
            let (output,_)=render(&ctx,Some(field.rect.center()),|ui|draw(ui,&mut value));
            assert_color(&output,HINT,APPROVED);
            ctx.memory_mut(|memory|memory.request_focus(field.id));
            let (output,focused)=render(&ctx,Some(field.rect.center()),|ui|draw(ui,&mut value));
            assert!(focused.has_focus(),"input focus not exercised: {kind}");
            assert_color(&output,HINT,APPROVED);
            value=VALUE.to_owned();
            let (output,_)=render(&ctx,None,|ui|draw(ui,&mut value));
            assert_color(&output,VALUE,theme::text_ink(theme::TextRole::Value,theme::TextState::Normal));
            assert!(colors(&output,HINT).is_empty(),"hint survives nonempty input");
            value.clear();
            let (output,_)=render(&ctx,None,|ui|draw(ui,&mut value));
            assert_color(&output,HINT,APPROVED);
            assert!(value.is_empty());
        }
    }

    #[test]
    fn actual_dropdown_caption_ink_distinguishes_selection_and_valid_empty_filters(){
        for kind in 0..4{
            let ctx=test_context();
            let mut selected=String::new();
            let choices=[ManagementSearchChoice::new("id".into(),VALUE.into(),VALUE.into())];
            let draw=|ui:&mut Ui,selected:&mut String,placeholder:bool|{
                let caption=if placeholder{HINT}else{VALUE};
                match kind{
                    0=>crate::dropdown::management_dropdown(ui,
                        DropdownCaption::new(caption,placeholder),240.0,true,|_|{}),
                    1=>crate::dropdown::management_searchable_dropdown(ui,
                        DropdownCaption::new(caption,placeholder),240.0,true,
                        selected,&choices,"Search"),
                    2=>crate::dropdown::management_dropdown_values(ui,
                        &typography::inline_body_values(&[(caption,None)]),
                        240.0,true,placeholder,|_|{}),
                    // The empty category value is deliberately retained. In
                    // filter mode it is a valid "all categories" selection.
                    _=>crate::category_dropdown::category_dropdown(ui,&[],selected,
                        240.0,caption,true,true,placeholder),
                }
            };
            let (output,trigger)=render(&ctx,None,|ui|draw(ui,&mut selected,true));
            assert_color(&output,HINT,APPROVED);
            let (output,_)=render(&ctx,Some(trigger.rect.center()),|ui|draw(ui,&mut selected,true));
            assert_color(&output,HINT,APPROVED);
            if kind!=3{selected="id".to_owned();}
            let (output,_)=render(&ctx,None,|ui|draw(ui,&mut selected,false));
            assert_color(&output,VALUE,theme::text_ink(theme::TextRole::Value,theme::TextState::Normal));
            assert!(colors(&output,HINT).is_empty(),"hint survives selection");
            selected.clear();
            let (output,_)=render(&ctx,None,|ui|draw(ui,&mut selected,true));
            assert_color(&output,HINT,APPROVED);
        }
    }

    #[test]
    fn production_input_hints_must_use_shared_placeholder_builder(){
        fn check(name:&str,source:&str)->Vec<String>{
            let hint=regex::Regex::new(r"\.\s*hint_text\s*\(").unwrap();
            let shared=regex::Regex::new(r"^\s*input_placeholder\s*\(").unwrap();
            let mut hits=Vec::new();
            for m in hint.find_iter(source){
                let start=source[..m.start()].rfind('\n').map_or(0,|i|i+1);
                if source[start..m.start()].trim_start().starts_with("//"){continue;}
                if name!="input/mod.rs"||!shared.is_match(&source[m.end()..]){
                    let line=source[..m.start()].bytes().filter(|b|*b==b'\n').count()+1;
                    hits.push(format!("{name}:{line}: use the shared input placeholder builder"));
                }
            }
            hits
        }
        fn scan(root:&std::path::Path,path:&std::path::Path,hits:&mut Vec<String>){
            for entry in std::fs::read_dir(path).expect("read Rust source directory"){
                let p=entry.expect("source entry").path();
                if p.is_dir(){scan(root,&p,hits);continue;}
                if p.extension().and_then(|v|v.to_str())!=Some("rs"){continue;}
                let name=p.strip_prefix(root).unwrap().to_string_lossy().replace('\\',"/");
                if name.ends_with("regression_tests.rs")||name=="ui_regressions.rs"||name=="ui_test_support.rs"{continue;}
                let source=std::fs::read_to_string(&p).expect("read source");
                if source.starts_with("#![cfg(test)]"){continue;}
                hits.extend(check(&name,&production_source_for_contract(&source)));
            }
        }
        assert_eq!(check("product_manager.rs","editor.hint_text(\"hint\")").len(),1);
        assert_eq!(check("input/mod.rs","editor.hint_text(hint)").len(),1);
        assert!(check("input/mod.rs","editor.hint_text(input_placeholder(hint))").is_empty());
        let root=std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut hits=Vec::new();
        scan(&root,&root,&mut hits);
        assert!(hits.is_empty(),"placeholder ownership violations:\n{}",hits.join("\n"));
    }
}


// Cross-component invariants must hold for translated/user-entered text, not
// merely the Korean caption used by a particular screen.
#[test]
fn basic_ui_shared_controls_keep_fixed_baselines_across_dynamic_labels(){
    let mut failures=Vec::new();
    let mut largest_content_delta=0.0_f32;
    let mut largest_handoff_delta=0.0_f32;
    let corpus=["a","A","gypq","12345","DEV 01","\u{d55c}\u{ae00}"];
    for dpi in [1.0_f32,1.25,1.5]{
        for width in [1920.0,1100.0]{
            let screen=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(width,600.0));
            for mode in 0..5{
                let ctx=test_context();
                let mut anchor:Option<(f32,Rect)>=None;
                for label in corpus{
                    let mut bounds=Rect::NOTHING;
                    let mut draft=label.to_owned();
                    let mut render=||{
                        let mut raw=egui::RawInput{screen_rect:Some(screen),..Default::default()};
                        raw.viewports.get_mut(&raw.viewport_id).unwrap().native_pixels_per_point=Some(dpi);
                        ctx.run(raw,|ctx|{
                            egui::CentralPanel::default().show(ctx,|ui|{
                                bounds=match mode{
                                    0=>crate::button::action_with_min_width(ui,label,theme::ButtonRole::Standard,true,180.0).rect,
                                    1=>crate::category_tree::category_tree_row(ui,crate::category_tree::CategoryTreeRow{
                                        name:label,summary:"",depth:0,ancestor_guides:&[],is_last:true,
                                        root:false,has_children:false,open:false,selected:false
                                    }).rect,
                                    2=>crate::composite_client::message_chooser_row(ui,label,"",false).rect,
                                    3=>crate::dropdown::management_dropdown(ui,label,180.0,true,|_|{}).rect,
                                    _=>{
                                        let row=crate::composite_reception::reception_item_row(ui,label,"1\u{ac1c}","53,000\u{c6d0}",[false;3],true,true);
                                        row.product.rect
                                    }
                                };
                            });
                        })
                    };
                    let _=render();let _=render();
                    let out=render();
                    let labels=crate::ui_test_support::painted_labels(&out,screen);
                    let glyph=labels.iter().find(|v|v.text==label).unwrap_or_else(||panic!("mode {mode} missing {label}"));
                    let baseline=glyph.baseline-bounds.center().y;
                    if let Some((expected,old))=anchor{
                        largest_content_delta=largest_content_delta.max((baseline-expected).abs()*dpi);
                        if (baseline-expected).abs()*dpi>0.05{
                            failures.push(format!("mode {mode} DPI {dpi} width {width} {label}: baseline delta {:.2}px",(baseline-expected)*dpi));
                        }
                        assert!((bounds.height()-old.height()).abs()<=0.5,"shared row height changed");
                    }else{anchor=Some((baseline,bounds));}
                    if mode==4{
                        let mut raw=egui::RawInput{screen_rect:Some(screen),..Default::default()};
                        raw.viewports.get_mut(&raw.viewport_id).unwrap().native_pixels_per_point=Some(dpi);
                        let edit=ctx.run(raw,|ctx|{
                            egui::CentralPanel::default().show(ctx,|ui|{
                                let row=crate::composite_reception::reception_item_row(ui,label,"1\u{ac1c}","53,000\u{c6d0}",[false;3],true,true);
                                crate::input::reception_inline_cell_editor(ui,row.product.rect,&mut draft,true,Some(row.product.rect.center()));
                            });
                        });
                        let values=crate::ui_test_support::painted_labels(&edit,screen);
                        let edited=values.iter().filter(|v|v.text==label).last().expect("actual overlay text");
                        largest_handoff_delta=largest_handoff_delta.max((edited.baseline-glyph.baseline).abs()*dpi);
                        if (edited.baseline-glyph.baseline).abs()*dpi>1.05{
                            failures.push(format!("product read/edit {label} DPI {dpi}: baseline delta {:.2}px",(edited.baseline-glyph.baseline)*dpi));
                        }
                    }
                }
            }
        }
    }
    println!("basic UI dynamic label audit: {} mismatches; content max {largest_content_delta:.9}px; read/edit max {largest_handoff_delta:.9}px",failures.len());
    assert!(failures.is_empty(),"{}",failures.join("\n"));
}


#[test]
fn basic_ui_native_hit_targets_and_permissions_survive_resize(){
    for dpi in [1.0_f32,1.25,1.5]{
        let ctx=test_context();
        let mut action_count=0;
        let mut checked=false;
        let mut selected=0;
        let mut draw=|events:Vec<egui::Event>,enabled:bool,width:f32|{
            let mut button=Rect::NOTHING;
            let mut checkbox=Rect::NOTHING;
            let mut trigger=Rect::NOTHING;
            let mut option=None;
            let mut ids=None;
            let mut raw=egui::RawInput{
                screen_rect:Some(Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(width,600.0))),
                events,focused:true,..Default::default()
            };
            raw.viewports.get_mut(&raw.viewport_id).unwrap().native_pixels_per_point=Some(dpi);
            let _=ctx.run(raw,|ctx|{
                egui::CentralPanel::default().show(ctx,|ui|{
                    let response=crate::button::action_with_min_width(ui,"Apply",theme::ButtonRole::Standard,enabled,160.0);
                    if response.clicked(){action_count+=1;}
                    button=response.rect;
                    let check=crate::checkbox::checkbox_list_row(ui,"shared-basic-check",&mut checked,"Test 01",enabled,theme::INPUT_HEIGHT);
                    checkbox=check.rect;
                    let label=if selected==0{"Choice A"}else{"Choice B"};
                    let choice=crate::dropdown::management_dropdown(ui,label,160.0,enabled,|menu|{
                        crate::dropdown::management_dropdown_option(menu,&mut selected,0,"Choice A");
                        option=Some(crate::dropdown::management_dropdown_option(menu,&mut selected,1,"Choice B").rect);
                    });
                    trigger=choice.rect;
                    ids=Some((response.id,check.id,choice.id));
                });
            });
            (button,checkbox,trigger,option,action_count,checked,selected,ids.unwrap())
        };
        let press=|pos,pressed|egui::Event::PointerButton{pos,button:egui::PointerButton::Primary,pressed,modifiers:egui::Modifiers::NONE};
        for width in [1920.0,1100.0,1920.0]{
            let _=draw(vec![],true,width);
            let base=draw(vec![],true,width);
            let initial_count=base.4;
            let initial_check=base.5;
            // Every target has its own nonoverlapping hitbox; hover or press alone
            // must not change application data, release commits exactly once.
            assert!(base.0.bottom()<=base.1.top()&&base.1.bottom()<=base.2.top());
            for target in [base.0,base.1,base.2]{
                let pos=target.center();
                let disabled=draw(vec![egui::Event::PointerMoved(pos)],false,width);
                assert_eq!((disabled.0,disabled.1,disabled.2),(base.0,base.1,base.2));
                let _=draw(vec![press(pos,true)],false,width);
                let blocked=draw(vec![press(pos,false)],false,width);
                assert_eq!((blocked.4,blocked.5,blocked.6),(initial_count,initial_check,base.6));
                assert!(blocked.3.is_none(),"disabled selector must not open");
            }
            let _=draw(vec![egui::Event::PointerMoved(base.0.center())],true,width);
            let _=draw(vec![press(base.0.center(),true)],true,width);
            let result=draw(vec![press(base.0.center(),false)],true,width);
            assert_eq!(result.4,initial_count+1,"enabled button must activate exactly once");
            let _=draw(vec![egui::Event::PointerMoved(base.1.center())],true,width);
            let _=draw(vec![press(base.1.center(),true)],true,width);
            let result=draw(vec![press(base.1.center(),false)],true,width);
            assert_eq!(result.5,!initial_check,"enabled checkbox must toggle exactly once");
            let _=draw(vec![egui::Event::PointerMoved(base.2.center())],true,width);
            let _=draw(vec![press(base.2.center(),true)],true,width);
            let _=draw(vec![press(base.2.center(),false)],true,width);
            let popup=draw(vec![],true,width);
            let option=popup.3.expect("enabled dropdown must open actual menu");
            assert!((popup.0.height()-base.0.height()).abs()<=0.5);
            let _=draw(vec![egui::Event::PointerMoved(option.center())],true,width);
            let _=draw(vec![press(option.center(),true)],true,width);
            let selected=draw(vec![press(option.center(),false)],true,width);
            assert_eq!(selected.6,1,"native dropdown option must update value");
            let closed=draw(vec![],true,width);
            assert!(closed.3.is_none(),"menu must close after a selection");
            assert_eq!((closed.0,closed.1,closed.2),(base.0,base.1,base.2));
            // Native keyboard activation must not depend on pointer location.
            let key=|key,pressed|egui::Event::Key{key,physical_key:Some(key),pressed,repeat:false,modifiers:egui::Modifiers::NONE};
            ctx.memory_mut(|memory|memory.request_focus(closed.7.0));
            let _=draw(vec![],true,width);
            let _=draw(vec![key(egui::Key::Enter,true)],true,width);
            let entered=draw(vec![key(egui::Key::Enter,false)],true,width);
            assert_eq!(entered.4,closed.4+1,"focused button keyboard activation");
            ctx.memory_mut(|memory|memory.request_focus(entered.7.1));
            let _=draw(vec![],true,width);
            let _=draw(vec![key(egui::Key::Space,true)],true,width);
            let toggled=draw(vec![key(egui::Key::Space,false)],true,width);
            assert_eq!(toggled.5,!entered.5,"focused checkbox keyboard activation");
        }
    }
}


#[test]
fn basic_ui_native_hint_mask_selection_and_long_input_stay_in_slot(){
    use egui::{Event,Key,Modifiers,Align};
    let screen=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(800.0,400.0));
    let key=|key,modifiers| Event::Key{key,physical_key:Some(key),pressed:true,repeat:false,modifiers};
    let all=Modifiers{ctrl:true,command:true,..Modifiers::NONE};
    let hint="Search item 01";
    let sample="aAg9";
    let pasted="aAg9\u{c804}0123456789".repeat(5);
    for scale in [1.0_f32,1.25,1.5]{
        for width in [110.0_f32,260.0]{
            for masked in [false,true]{
                let ctx=test_context();
                let mut value=String::new();
                let mut draw=|events:Vec<Event>|{
                    let mut raw=egui::RawInput{screen_rect:Some(screen),events,focused:true,..Default::default()};
                    raw.viewports.get_mut(&raw.viewport_id).unwrap().native_pixels_per_point=Some(scale);
                    let mut control=None;
                    let output=ctx.run(raw,|ctx|{
                        egui::CentralPanel::default().show(ctx,|ui|{
                            let response=if masked{
                                // Exactly the shared editor and length limit used in license registration.
                                let edit=crate::input::form_singleline_editor(ui,&mut value,
                                    crate::typography::input_control_font(),width,Align::LEFT)
                                    .password(true).char_limit(43);
                                crate::input::allocate_singleline_field(ui,Vec2::new(width,theme::INPUT_HEIGHT),edit,Some(true))
                            }else{
                                crate::input::flexible_text_field(ui,&mut value,width,hint)
                            };
                            response.request_focus();
                            let next=ui.allocate_exact_size(Vec2::new(80.0,20.0),egui::Sense::hover()).0;
                            control=Some((response.rect,next));
                        });
                    });
                    let (rect,next)=control.unwrap();
                    let expected=if value.is_empty(){if masked{String::new()}else{hint.to_owned()}}
                        else if masked{std::iter::repeat_n(egui::epaint::text::PASSWORD_REPLACEMENT_CHAR,value.chars().count()).collect()}
                        else{value.clone()};
                    let painted=crate::ui_test_support::painted_labels(&output,screen);
                    if masked&&!value.is_empty(){
                        assert!(painted.iter().all(|item|item.text!=value),"masked field exposed raw text");
                    }
                    let paint=painted.iter().find(|item|item.text==expected);
                    if !expected.is_empty(){
                        let paint=paint.expect("plain hint/value or masked glyphs must be painted");
                        assert_eq!(paint.font.as_ref(),Some(&crate::typography::input_control_font()));
                        assert!(paint.ink.top()>=rect.top()-0.5&&paint.ink.bottom()<=rect.bottom()+0.5,
                            "vertical clipping/movement at scale {scale} masked={masked}");
                    }
                    let copied=output.platform_output.commands.iter().any(|c|matches!(c,egui::OutputCommand::CopyText(_)));
                    (value.clone(),rect,next,paint.map(|p|p.baseline),output.platform_output.ime.map(|i|i.cursor_rect),copied)
                };
                let _=draw(vec![]);
                let empty=draw(vec![]);
                let typed=draw(vec![Event::Text(sample.into())]);
                assert_eq!(typed.0,sample);
                let plain_baseline=typed.3.unwrap();
                let baseline_cursor=typed.4.expect("focused native caret");
                let assert_geometry=|result:&(String,Rect,Rect,Option<f32>,Option<Rect>,bool)|{
                    assert_eq!((result.1,result.2),(empty.1,empty.2),"field/following slot moved");
                    if let Some(baseline)=result.3{assert!((baseline-plain_baseline).abs()*scale<=1.05,
                        "hint/mask/value baseline drift {baseline} vs {plain_baseline} at {scale}");}
                    if let Some(cursor)=result.4{assert!((cursor.top()-baseline_cursor.top()).abs()*scale<=1.05,
                        "caret moved vertically");}
                };
                assert_geometry(&empty);
                assert_geometry(&typed);
                let selected=draw(vec![key(Key::A,all)]);
                assert_geometry(&selected);
                let copy=draw(vec![Event::Copy]);
                assert_eq!(copy.5,!masked,"copy must respect mask");
                assert_eq!(copy.0,sample);
                let long=draw(vec![Event::Paste(pasted.clone())]);
                if masked{assert_eq!(long.0,pasted.chars().take(43).collect::<String>());}
                else{assert_eq!(long.0,pasted);}
                assert_geometry(&long);
                assert_geometry(&draw(vec![]));
                let _=draw(vec![key(Key::A,all)]);
                let cleared=draw(vec![key(Key::Backspace,Modifiers::NONE)]);
                assert!(cleared.0.is_empty(),"select-all/backspace must clear field");
                assert_geometry(&cleared);
                assert_geometry(&draw(vec![]));
            }
        }
    }
}

#[test]
fn basic_ui_dropdown_at_viewport_edges_can_select_and_dismiss(){
    for scale in [1.0_f32,1.25,1.5]{
        for bottom in [false,true]{
            let ctx=test_context();
            let screen=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(420.0,340.0));
            let mut chosen=0;
            let mut draw=|events:Vec<egui::Event>|{
                let mut raw=egui::RawInput{screen_rect:Some(screen),events,focused:true,..Default::default()};
                raw.viewports.get_mut(&raw.viewport_id).unwrap().native_pixels_per_point=Some(scale);
                let mut owner=None;
                let mut rows=Vec::new();
                let _=ctx.run(raw,|ctx|{
                    crate::overlay::begin_frame(ctx);
                    egui::CentralPanel::default().show(ctx,|ui|{
                        if bottom{ui.add_space(275.0);}
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center),|ui|{
                            let label=if chosen==0{"Choice A"}else{"Choice B long caption"};
                            let response=crate::dropdown::management_dropdown(ui,label,120.0,true,|menu|{
                                rows.push(crate::dropdown::management_dropdown_option(menu,&mut chosen,0,"Choice A").rect);
                                rows.push(crate::dropdown::management_dropdown_option(menu,&mut chosen,1,"Choice B long caption").rect);
                            });
                            owner=Some((response.rect,response.id));
                        });
                    });
                    crate::overlay::finish_frame(ctx);
                });
                (owner.unwrap(),rows,chosen)
            };
            let click=|pos,pressed|egui::Event::PointerButton{pos,button:egui::PointerButton::Primary,pressed,modifiers:egui::Modifiers::NONE};
            let _=draw(vec![]);
            let base=draw(vec![]);
            let trigger=base.0.0;
            assert!(screen.contains_rect(trigger),"trigger outside viewport");
            for cancel in [true,false]{
                let p=trigger.center();
                let _=draw(vec![egui::Event::PointerMoved(p)]);
                let _=draw(vec![click(p,true)]);
                let _=draw(vec![click(p,false)]);
                let _=draw(vec![]);
                let open=draw(vec![]);
                assert_eq!(open.1.len(),2,"menu did not open");
                for row in &open.1{
                    assert!(screen.expand(1.0).contains_rect(*row),"option outside viewport: {row:?}");
                    assert!(!row.intersects(trigger),"popup option covers trigger {row:?}");
                }
                if bottom{assert!(open.1.last().unwrap().bottom()<=trigger.top()+1.0,"menu must flip above bottom edge");}
                if cancel{
                    let outside=egui::pos2(20.0,screen.center().y);
                    let _=draw(vec![egui::Event::PointerMoved(outside)]);
                    let _=draw(vec![click(outside,true)]);
                    let _=draw(vec![click(outside,false)]);
                    let closed=draw(vec![]);
                    assert!(closed.1.is_empty(),"outside click must close popup");
                    assert_eq!(closed.2,0);
                }else{
                    let choice=open.1[1].center();
                    let _=draw(vec![egui::Event::PointerMoved(choice)]);
                    let _=draw(vec![click(choice,true)]);
                    let _=draw(vec![click(choice,false)]);
                    let closed=draw(vec![]);
                    assert!(closed.1.is_empty(),"selection must close popup");
                    assert_eq!(closed.2,1,"visible option must change value");
                    assert_eq!(closed.0.0,trigger,"selection changed trigger geometry");
                }
            }
        }
    }
}


#[test]
fn basic_ui_native_multiline_paste_undo_redo_preserves_value_and_slot(){
    use egui::{Event,Key,Modifiers};
    let screen=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(600.0,340.0));
    let ctrl=Modifiers{ctrl:true,command:true,..Modifiers::NONE};
    let key=|key,modifiers|Event::Key{key,physical_key:Some(key),pressed:true,repeat:false,modifiers};
    let before="Original aAg9 \u{c804}";
    let pasted="First\nSecond\r\nThird\u{c800}";
    let expected=pasted.replace(['\r','\n']," ");
    for dpi in [1.0_f32,1.25,1.5]{
        for width in [110.0_f32,260.0]{
            let ctx=test_context();
            let mut value=before.to_owned();
            let mut time=0.0;
            let mut draw=|events:Vec<Event>|{
                time+=0.6;
                let mut raw=egui::RawInput{screen_rect:Some(screen),events,focused:true,time:Some(time),..Default::default()};
                raw.viewports.get_mut(&raw.viewport_id).unwrap().native_pixels_per_point=Some(dpi);
                let mut measured=None;
                let output=ctx.run(raw,|ctx|{
                    egui::CentralPanel::default().show(ctx,|ui|{
                        let field=crate::input::flexible_text_field(ui,&mut value,width,"Initial hint");
                        field.request_focus();
                        let next=ui.allocate_exact_size(Vec2::new(80.0,20.0),egui::Sense::hover()).0;
                        measured=Some((field.rect,next,field.id));
                    });
                });
                let (rect,next,id)=measured.unwrap();
                let selection=egui::TextEdit::load_state(&ctx,id).and_then(|state|state.cursor.char_range()).map(|range|(range.primary.index,range.secondary.index));
                let labels=crate::ui_test_support::painted_labels(&output,screen);
                let baseline=labels.iter().find(|label|label.text==value).map(|label|label.baseline);
                (value.clone(),rect,next,selection,baseline,output.platform_output.ime.map(|i|i.cursor_rect))
            };
            let _=draw(vec![]);
            let stable=draw(vec![]);
            let selected=draw(vec![key(Key::A,ctrl)]);
            let range=selected.3.unwrap();
            assert_eq!((range.0.min(range.1),range.0.max(range.1)),(0,before.chars().count()));
            // Establish the pre-paste selection as a native undo point.
            let _=draw(vec![]);
            let _=draw(vec![]);
            let inserted=draw(vec![Event::Paste(pasted.into())]);
            assert_eq!(inserted.0,expected,"single-line paste must preserve text after newline as spaces");
            let _=draw(vec![]);
            let _=draw(vec![]);
            let undone=draw(vec![key(Key::Z,ctrl)]);
            assert_eq!(undone.0,before,"undo must restore exact pre-paste value");
            let restored=undone.3.unwrap();
            assert_eq!((restored.0.min(restored.1),restored.0.max(restored.1)),(0,before.chars().count()),"undo must restore pre-paste selection");
            let redone=draw(vec![key(Key::Y,ctrl)]);
            assert_eq!(redone.0,expected,"redo must restore exact pasted value");
            assert_eq!(redone.3,inserted.3,"redo must restore post-paste caret");
            for frame in [selected,inserted,undone,redone,draw(vec![])]{
                assert_eq!((frame.1,frame.2),(stable.1,stable.2),"input or neighboring control moved");
                assert!((frame.4.unwrap()-stable.4.unwrap()).abs()*dpi<=1.05,"baseline changed");
                assert!((frame.5.unwrap().top()-stable.5.unwrap().top()).abs()*dpi<=1.05,"caret moved vertically");
            }
        }
    }
}

#[test]
fn basic_ui_native_dropdown_keyboard_escape_keeps_selection(){
    for dpi in [1.0_f32,1.25,1.5]{
        for width in [420.0_f32,1100.0]{
            let ctx=test_context();
            let screen=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(width,340.0));
            let mut chosen=0;
            let mut draw=|events:Vec<egui::Event>|{
                let mut raw=egui::RawInput{screen_rect:Some(screen),events,focused:true,..Default::default()};
                raw.viewports.get_mut(&raw.viewport_id).unwrap().native_pixels_per_point=Some(dpi);
                let mut owner=None;
                let mut rows=Vec::new();
                let mut neighbor=None;
                let mut after=None;
                let _=ctx.run(raw,|ctx|{
                    crate::overlay::begin_frame(ctx);
                    egui::CentralPanel::default().show(ctx,|ui|{
                        let previous=crate::button::action_with_min_width(ui,"Previous",theme::ButtonRole::Standard,true,120.0);
                        neighbor=Some(previous.id);
                        ui.add_space(230.0);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center),|ui|{
                            let response=crate::dropdown::management_dropdown(ui,"Choice A",120.0,true,|menu|{
                                rows.push(crate::dropdown::management_dropdown_option(menu,&mut chosen,0,"Choice A").rect);
                                rows.push(crate::dropdown::management_dropdown_option(menu,&mut chosen,1,"Choice B").rect);
                            });
                            owner=Some((response.id,response.rect));
                            after=Some(crate::button::action_with_min_width(ui,"Next",theme::ButtonRole::Standard,true,80.0).id);
                        });
                    });
                    crate::overlay::finish_frame(ctx);
                });
                (owner.unwrap(),rows,chosen,ctx.memory(|m|m.focused()),neighbor.unwrap(),after.unwrap())
            };
            let key=|key,pressed|egui::Event::Key{key,physical_key:Some(key),pressed,repeat:false,modifiers:egui::Modifiers::NONE};
            let _=draw(vec![]);
            let base=draw(vec![]);
            ctx.memory_mut(|memory|memory.request_focus(base.4));
            let _=draw(vec![]);
            let _=draw(vec![key(egui::Key::Tab,true)]);
            let tabbed=draw(vec![key(egui::Key::Tab,false)]);
            assert_eq!(tabbed.3,Some(base.0.0),"Tab from prior control must reach dropdown");
            let _=draw(vec![key(egui::Key::Enter,true)]);
            let _=draw(vec![key(egui::Key::Enter,false)]);
            let open=draw(vec![]);
            assert_eq!(open.1.len(),2,"keyboard Enter must open dropdown");
            assert!(open.1.iter().all(|row|screen.expand(1.0).contains_rect(*row)));
            assert!(open.1.last().unwrap().bottom()<=base.0.1.top()+1.0);
            let _=draw(vec![key(egui::Key::Escape,true)]);
            let closed=draw(vec![key(egui::Key::Escape,false)]);
            assert!(closed.1.is_empty(),"Escape must close dropdown");
            assert_eq!(closed.2,base.2,"Escape may not change selection");
            assert_eq!(closed.0,base.0,"Escape changed trigger position or ID");
            assert_eq!(closed.3,Some(base.0.0),"Escape must restore the live keyboard-opened trigger");
            let _=draw(vec![key(egui::Key::Tab,true)]);
            let after=draw(vec![key(egui::Key::Tab,false)]);
            assert_eq!(after.3,Some(base.5),"Tab after Escape must continue to the next control");
        }
    }
}

#[test]
fn basic_ui_native_tab_hint_ime_and_mask_boundary(){
    use egui::{Event,Key,Modifiers,ImeEvent,Align};
    let screen=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(800.0,400.0));
    let hint="Search item 01";
    let key=|key,pressed,modifiers|Event::Key{key,physical_key:Some(key),pressed,repeat:false,modifiers};
    let ctrl=Modifiers{ctrl:true,command:true,..Modifiers::NONE};
    for dpi in [1.0_f32,1.25,1.5]{
        for width in [110.0_f32,260.0]{
            for masked in [false,true]{
                let ctx=test_context();
                let mut value=String::new();
                let mut draw=|events:Vec<Event>|{
                    let mut raw=egui::RawInput{screen_rect:Some(screen),events,focused:true,..Default::default()};
                    raw.viewports.get_mut(&raw.viewport_id).unwrap().native_pixels_per_point=Some(dpi);
                    let mut measured=None;
                    let output=ctx.run(raw,|ctx|{
                        egui::CentralPanel::default().show(ctx,|ui|{
                            let prev=crate::button::action_with_min_width(ui,"Previous",theme::ButtonRole::Standard,true,120.0);
                            let field=if masked{
                                let edit=crate::input::form_singleline_editor(ui,&mut value,crate::typography::input_control_font(),width,Align::LEFT)
                                    .password(true).char_limit(43);
                                crate::input::allocate_singleline_field(ui,Vec2::new(width,theme::INPUT_HEIGHT),edit,Some(true))
                            }else{
                                crate::input::flexible_text_field(ui,&mut value,width,hint)
                            };
                            let next=ui.allocate_exact_size(Vec2::new(80.0,20.0),egui::Sense::hover()).0;
                            measured=Some((prev.id,field.id,field.rect,next));
                        });
                    });
                    let (prev,id,rect,next)=measured.unwrap();
                    let labels=crate::ui_test_support::painted_labels(&output,screen);
                    let hint_visible=labels.iter().any(|label|label.text==hint);
                    let copies:Vec<_>=output.platform_output.commands.iter().filter_map(|command|match command{
                        egui::OutputCommand::CopyText(text)=>Some(text.clone()),_=>None
                    }).collect();
                    let selection=egui::TextEdit::load_state(&ctx,id).and_then(|state|state.cursor.char_range()).map(|range|(range.primary.index,range.secondary.index));
                    if masked&&!value.is_empty(){
                        assert!(labels.iter().all(|label|label.text!=value),"masked field exposes raw value");
                    }
                    (value.clone(),prev,id,rect,next,ctx.memory(|m|m.focused()),hint_visible,copies,selection,output.platform_output.ime.map(|i|i.cursor_rect))
                };
                let _=draw(vec![]);
                let base=draw(vec![]);
                ctx.memory_mut(|m|m.request_focus(base.1));
                let _=draw(vec![]);
                let _=draw(vec![key(Key::Tab,true,Modifiers::NONE)]);
                let tabbed=draw(vec![key(Key::Tab,false,Modifiers::NONE)]);
                assert_eq!(tabbed.5,Some(base.2),"keyboard Tab did not focus editor");
                assert!(tabbed.0.is_empty());
                assert_eq!(tabbed.6,!masked,"empty hint visibility");
                let _=draw(vec![key(Key::A,true,ctrl)]);
                let copied=draw(vec![Event::Copy]);
                assert!(copied.7.iter().all(|s|s.is_empty()),"empty placeholder must not be copied");
                let base_cursor=tabbed.9.unwrap();
                let check=|frame:&(String,egui::Id,egui::Id,Rect,Rect,Option<egui::Id>,bool,Vec<String>,Option<(usize,usize)>,Option<Rect>)|{
                    assert_eq!((frame.2,frame.3,frame.4),(base.2,base.3,base.4),"field or neighboring slot moved");
                    assert_eq!(frame.5,Some(base.2),"editor lost focus");
                    assert!((frame.9.unwrap().top()-base_cursor.top()).abs()*dpi<=1.05,"caret moved vertically");
                };
                if masked{
                    let typed=draw(vec![Event::Text("aAg9".into())]);
                    assert_eq!(typed.0,"aAg9");
                    check(&typed);
                    let home=draw(vec![key(Key::Home,true,Modifiers::NONE)]);
                    assert_eq!(home.8,Some((0,0)));
                    let deleted=draw(vec![key(Key::Delete,true,Modifiers::NONE)]);
                    assert_eq!(deleted.0,"Ag9");
                    let end=draw(vec![key(Key::End,true,Modifiers::NONE)]);
                    assert_eq!(end.8,Some((3,3)));
                    let back=draw(vec![key(Key::Backspace,true,Modifiers::NONE)]);
                    assert_eq!(back.0,"Ag");
                    check(&home);check(&deleted);check(&end);check(&back);
                    let _=draw(vec![key(Key::A,true,ctrl)]);
                    let max=draw(vec![Event::Paste("Q".repeat(42))]);
                    assert_eq!(max.0.len(),42);
                    let pre=draw(vec![Event::Ime(ImeEvent::Enabled),Event::Ime(ImeEvent::Preedit("\u{c800}".into()))]);
                    let change=draw(vec![Event::Ime(ImeEvent::Preedit("\u{c804}".into()))]);
                    let commit=draw(vec![Event::Ime(ImeEvent::Commit("\u{c804}".into()))]);
                    assert_eq!(commit.0,format!("{}\u{c804}","Q".repeat(42)),"IME commit must preserve the prefix at the limit");
                    let blocked=draw(vec![Event::Text("X".into())]);
                    assert_eq!(blocked.0,commit.0,"character limit must prevent overflow");
                    for frame in [&max,&pre,&change,&commit,&blocked]{check(frame);}
                    let remaining=draw(vec![key(Key::Backspace,true,Modifiers::NONE)]);
                    assert_eq!(remaining.0,"Q".repeat(42));
                    let pre_many=draw(vec![Event::Ime(ImeEvent::Enabled),Event::Ime(ImeEvent::Preedit("\u{c800}\u{ac00}".into()))]);
                    let update_many=draw(vec![Event::Ime(ImeEvent::Preedit("\u{c804}\u{ac01}".into()))]);
                    let commit_many=draw(vec![Event::Ime(ImeEvent::Commit("\u{c804}\u{ac01}".into()))]);
                    assert_eq!(commit_many.0,format!("{}\u{c804}","Q".repeat(42)),"over-capacity IME must retain existing prefix and enforce the limit");
                    let full_pre=draw(vec![Event::Ime(ImeEvent::Enabled),Event::Ime(ImeEvent::Preedit("\u{c800}\u{ac00}".into()))]);
                    let full_commit=draw(vec![Event::Ime(ImeEvent::Commit("\u{c804}\u{ac01}".into()))]);
                    assert_eq!(full_commit.0,commit_many.0,"full input must not lose existing characters");
                    for frame in [&remaining,&pre_many,&update_many,&commit_many,&full_pre,&full_commit]{check(frame);}
                }else{
                    let pre=draw(vec![Event::Ime(ImeEvent::Enabled),Event::Ime(ImeEvent::Preedit("\u{c800}".into()))]);
                    let change=draw(vec![Event::Ime(ImeEvent::Preedit("\u{c804}".into()))]);
                    let commit=draw(vec![Event::Ime(ImeEvent::Commit("\u{c804}".into()))]);
                    assert_eq!(commit.0,"\u{c804}");
                    for frame in [&pre,&change,&commit]{assert!(!frame.6,"hint overlapped composition");check(frame);}
                    let _=draw(vec![key(Key::A,true,ctrl)]);
                    let copied=draw(vec![Event::Copy]);
                    assert_eq!(copied.7,vec!["\u{c804}".to_owned()],"copy must contain only committed text");
                    check(&copied);
                }
            }
        }
    }
}

#[test]
fn basic_ui_selection_escape_never_restores_invalid_owner(){
    use egui::{Event,Key,Modifiers,PointerButton};
    let screen=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(800.0,400.0));
    let key=|key,pressed|Event::Key{key,physical_key:Some(key),pressed,repeat:false,modifiers:Modifiers::NONE};
    let click=|pos,pressed|Event::PointerButton{pos,button:PointerButton::Primary,pressed,modifiers:Modifiers::NONE};
    for dpi in [1.0_f32,1.25,1.5]{
        for scenario in ["disabled","removed","page","modal","pointer_open","outside","other_focus","generic"]{
            let ctx=test_context();
            let mut chosen=0;
            let mut draw=|events:Vec<Event>,boundary:bool|{
                let mut raw=egui::RawInput{screen_rect:Some(screen),events,focused:true,..Default::default()};
                raw.viewports.get_mut(&raw.viewport_id).unwrap().native_pixels_per_point=Some(dpi);
                let mut owner=None;
                let mut other=None;
                let mut rows=0;
                let _=ctx.run(raw,|ctx|{
                    crate::overlay::begin_frame(ctx);
                    crate::overlay::begin_page(ctx,"SelectionTest");
                    egui::CentralPanel::default().show(ctx,|ui|{
                        let previous=crate::button::action_with_min_width(ui,"Previous",theme::ButtonRole::Standard,true,120.0);
                        if !boundary||scenario!="removed"{
                            let enabled=!(boundary&&scenario=="disabled");
                            let options=|menu:&mut egui::Ui|{
                                rows+=1;
                                crate::dropdown::management_dropdown_option(menu,&mut chosen,0,"Choice A");
                                crate::dropdown::management_dropdown_option(menu,&mut chosen,1,"Choice B");
                            };
                            let trigger=if scenario=="generic"{
                                let trigger=crate::dropdown::management_dropdown_trigger(ui,"Generic",140.0,enabled,None);
                                crate::overlay::show_menu(&trigger,None,options);
                                trigger
                            }else{
                                crate::dropdown::management_dropdown(ui,"Choice A",140.0,enabled,options)
                            };
                            owner=Some((trigger.id,trigger.rect));
                        }
                        let next=crate::button::action_with_min_width(ui,"Other",theme::ButtonRole::Standard,true,120.0);
                        other=Some((previous.id,next.id,next.rect));
                        if boundary&&scenario=="other_focus"{next.request_focus();}
                    });
                    if boundary&&scenario=="page"{crate::overlay::begin_page(ctx,"OtherPage");}
                    if boundary&&scenario=="modal"{
                        crate::overlay::register_modal(ctx,egui::LayerId::new(egui::Order::Foreground,egui::Id::new("child")));
                    }
                    crate::overlay::finish_frame(ctx);
                });
                (owner,other.unwrap(),rows,chosen,ctx.memory(|m|m.focused()),egui::Popup::is_any_open(&ctx))
            };
            let _=draw(vec![],false);
            let base=draw(vec![],false);
            let (id,rect)=base.0.unwrap();
            if scenario=="pointer_open"{
                let p=rect.center();
                let _=draw(vec![Event::PointerMoved(p)],false);
                let _=draw(vec![click(p,true)],false);
                let _=draw(vec![click(p,false)],false);
            }else{
                ctx.memory_mut(|m|m.request_focus(base.1.0));
                let _=draw(vec![],false);
                let _=draw(vec![key(Key::Tab,true)],false);
                let focused=draw(vec![key(Key::Tab,false)],false);
                assert_eq!(focused.4,Some(id),"{scenario}: Tab must reach trigger");
                let _=draw(vec![key(Key::Enter,true)],false);
                let _=draw(vec![key(Key::Enter,false)],false);
            }
            let open=draw(vec![],false);
            assert!(open.5&&open.2>0,"{scenario}: popup must open before boundary");
            let closed=if scenario=="outside"{
                let p=egui::pos2(700.0,350.0);
                let _=draw(vec![Event::PointerMoved(p)],false);
                let _=draw(vec![click(p,true)],false);
                draw(vec![click(p,false)],false)
            }else{
                let _=draw(vec![key(Key::Escape,true)],true);
                draw(vec![key(Key::Escape,false)],true)
            };
            assert!(!closed.5,"{scenario}: popup did not close");
            assert_eq!(closed.3,0,"{scenario}: cancellation changed selection");
            assert_ne!(closed.4,Some(id),"{scenario}: invalid/pointer owner must not regain focus");
            if scenario=="other_focus"{assert_eq!(closed.4,Some(closed.1.1),"explicit new focus was stolen");}
        }
    }
}

#[test]
fn basic_ui_searchable_selection_escape_restores_trigger_from_search(){
    use egui::{Event,Key,Modifiers,PointerButton};
    let screen=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(800.0,400.0));
    let key=|key,pressed|Event::Key{key,physical_key:Some(key),pressed,repeat:false,modifiers:Modifiers::NONE};
    let click=|pos,pressed|Event::PointerButton{pos,button:PointerButton::Primary,pressed,modifiers:Modifiers::NONE};
    for dpi in [1.0_f32,1.25,1.5]{
        let ctx=test_context();
        let mut selected="a".to_owned();
        let options=[crate::dropdown::ManagementSearchChoice::new("a".into(),"Choice A".into(),"Alpha".into()),
            crate::dropdown::ManagementSearchChoice::new("b".into(),"Choice B".into(),"Beta".into())];
        let mut draw=|events:Vec<Event>|{
            let mut raw=egui::RawInput{screen_rect:Some(screen),events,focused:true,..Default::default()};
            raw.viewports.get_mut(&raw.viewport_id).unwrap().native_pixels_per_point=Some(dpi);
            let mut ids=None;
            crate::ui_test_support::begin_component_geometry();
            let output=ctx.run(raw,|ctx|{
                crate::overlay::begin_frame(ctx);
                egui::CentralPanel::default().show(ctx,|ui|{
                    let prev=crate::button::action_with_min_width(ui,"Previous",theme::ButtonRole::Standard,true,120.0);
                    let owner=crate::dropdown::management_searchable_dropdown(ui,"Choice A",140.0,true,&mut selected,&options,"Search choices");
                    ids=Some((prev.id,owner.id,owner.rect));
                });
                crate::overlay::finish_frame(ctx);
            });
            let trace=crate::ui_test_support::finish_component_geometry(screen);
            let search=trace.iter().find(|s|s.role=="input").map(|s|(s.control_id().unwrap(),s.rect));
            let labels=crate::ui_test_support::painted_labels(&output,screen);
            (ids.unwrap(),search,selected.clone(),ctx.memory(|m|m.focused()),egui::Popup::is_any_open(&ctx),labels.iter().any(|l|l.text=="Beta"))
        };
        let _=draw(vec![]);
        let base=draw(vec![]);
        ctx.memory_mut(|m|m.request_focus(base.0.0));
        let _=draw(vec![]);
        let _=draw(vec![key(Key::Tab,true)]);
        assert_eq!(draw(vec![key(Key::Tab,false)]).3,Some(base.0.1));
        let _=draw(vec![key(Key::Enter,true)]);
        let _=draw(vec![key(Key::Enter,false)]);
        let open=draw(vec![]);
        let (search_id,search_rect)=open.1.expect("searchable popup input rendered");
        let pos=search_rect.center();
        let _=draw(vec![Event::PointerMoved(pos)]);
        let _=draw(vec![click(pos,true)]);
        let _=draw(vec![click(pos,false)]);
        let typed=draw(vec![Event::Text("Beta".into())]);
        assert_eq!(typed.3,Some(search_id),"search editing focus");
        assert!(typed.5,"query painted");
        assert_eq!(typed.2,"a","search must not change selection");
        let _=draw(vec![key(Key::Escape,true)]);
        let closed=draw(vec![key(Key::Escape,false)]);
        assert!(!closed.4);
        assert_eq!(closed.2,"a");
        assert_eq!(closed.3,Some(base.0.1),"Escape from search must restore trigger");
    }
}

#[test]
fn basic_ui_native_open_dropdown_resize_and_scroll_selection(){
    use egui::{Event,Modifiers,PointerButton,MouseWheelUnit};
    let click=|pos,pressed|Event::PointerButton{pos,button:PointerButton::Primary,pressed,modifiers:Modifiers::NONE};
    for dpi in [1.0_f32,1.25,1.5]{
        let ctx=test_context();
        let mut chosen=0usize;
        let mut unrelated=0usize;
        let mut behind_hits=0usize;
        let wide=Vec2::new(1100.0,650.0);
        let narrow=Vec2::new(420.0,440.0);
        let mut draw=|events:Vec<Event>,size:Vec2|{
            let screen=Rect::from_min_size(egui::Pos2::ZERO,size);
            let mut raw=egui::RawInput{screen_rect:Some(screen),events,focused:true,..Default::default()};
            raw.viewports.get_mut(&raw.viewport_id).unwrap().native_pixels_per_point=Some(dpi);
            let mut owner=None;
            let mut rows=Vec::new();
            let mut other=None;
            let mut behind_rect=None;
            let _=ctx.run(raw,|ctx|{
                crate::overlay::begin_frame(ctx);
                egui::CentralPanel::default().show(ctx,|ui|{
                    let button=crate::button::action_with_min_width(ui,"Unrelated",theme::ButtonRole::Standard,true,120.0);
                    if button.clicked(){unrelated+=1;}
                    other=Some(button.rect);
                    ui.add_space(24.0);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center),|ui|{
                        let caption=format!("Choice {chosen:02}");
                        let trigger=crate::dropdown::management_dropdown(ui,&caption,140.0,true,|menu|{
                            for i in 0..32usize{
                                let label=format!("Choice {i:02}");
                                let row=crate::dropdown::management_dropdown_option(menu,&mut chosen,i,&label);
                                let visible=row.interact_rect.intersect(menu.clip_rect()).intersect(screen);
                                if visible.height()>row.rect.height()*0.9&&visible.width()>row.rect.width()*0.9{
                                    rows.push((i,visible));
                                }
                            }
                        });
                        owner=Some((trigger.id,trigger.rect));
                    });
                    let trigger_rect=owner.unwrap().1;
                    let above=Rect::from_min_max(egui::pos2(screen.left()+130.0,screen.top()),egui::pos2(screen.right(),trigger_rect.top()));
                    let below=Rect::from_min_max(egui::pos2(screen.left()+130.0,trigger_rect.bottom()),screen.right_bottom());
                    for (id,behind) in [("basic-ui-underlying-above",above),("basic-ui-underlying-below",below)]{
                        let hit=ui.interact(behind,egui::Id::new(id),egui::Sense::click());
                        if hit.clicked(){behind_hits+=1;}
                    }
                    behind_rect=Some([above,below]);
                });
                crate::overlay::finish_frame(ctx);
            });
            (owner.unwrap(),rows,other.unwrap(),chosen,unrelated,egui::Popup::is_any_open(&ctx),behind_rect.unwrap(),behind_hits)
        };
        let _=draw(vec![],wide);
        let base=draw(vec![],wide);
        let pos=base.0.1.center();
        let _=draw(vec![Event::PointerMoved(pos)],wide);
        let _=draw(vec![click(pos,true)],wide);
        let _=draw(vec![click(pos,false)],wide);
        let _=draw(vec![],wide);
        let open=draw(vec![],wide);
        assert!(open.5&&open.1.len()>2,"long list must be open and visible");
        let _=draw(vec![],narrow);
        let resized=draw(vec![],narrow);
        assert!(resized.5&&resized.1.len()>2,"resized popup must remain usable");
        assert_eq!(resized.0.0,base.0.0,"resize changed trigger identity");
        assert_eq!(resized.3,0,"resize changed selection");
        let first_last=resized.1.last().unwrap().0;
        let wheel_pos=resized.1[resized.1.len()/2].1.center();
        let _=draw(vec![Event::PointerMoved(wheel_pos)],narrow);
        for _ in 0..6{
            let _=draw(vec![Event::MouseWheel{unit:MouseWheelUnit::Point,delta:Vec2::new(0.0,-240.0),modifiers:Modifiers::NONE}],narrow);
        }
        let _=draw(vec![],narrow);
        let scrolled=draw(vec![],narrow);
        assert!(scrolled.5&&scrolled.1.iter().any(|(index,_)|*index>first_last),"wheel must reveal later options");
        let (target,target_rect)=*scrolled.1.iter().rev().find(|(index,row)|*index>first_last&&scrolled.6.iter().any(|behind|behind.contains(row.center())))
            .expect("later visible popup row must overlap a real background hit region");
        let p=target_rect.center();
        let _=draw(vec![Event::PointerMoved(p)],narrow);
        let _=draw(vec![click(p,true)],narrow);
        let _=draw(vec![click(p,false)],narrow);
        let closed=draw(vec![],narrow);
        assert!(!closed.5,"visible option must close resized menu");
        assert_eq!(closed.3,target,"visible row selection after resize/scroll");
        assert_eq!(closed.4,0,"selection must not activate unrelated control");
        assert_eq!(closed.7,0,"popup selection clicked through to the underlying region");
        // Same coordinates now hit the background after the popup closes:
        // prove the control was not simply unreachable for the test.
        let _=draw(vec![Event::PointerMoved(p)],narrow);
        let _=draw(vec![click(p,true)],narrow);
        let _=draw(vec![click(p,false)],narrow);
        assert_eq!(draw(vec![],narrow).7,1,"underlying region must be clickable after popup closes");
        // Reopen, cancel by outside click and ensure no selection change.
        let pos=closed.0.1.center();
        let _=draw(vec![Event::PointerMoved(pos)],narrow);
        let _=draw(vec![click(pos,true)],narrow);
        let _=draw(vec![click(pos,false)],narrow);
        let _=draw(vec![],narrow);
        let reopened=draw(vec![],narrow);
        assert!(reopened.5);
        let p=egui::pos2(20.0,400.0);
        let _=draw(vec![Event::PointerMoved(p)],narrow);
        let _=draw(vec![click(p,true)],narrow);
        let _=draw(vec![click(p,false)],narrow);
        let cancelled=draw(vec![],narrow);
        assert!(!cancelled.5);
        assert_eq!(cancelled.3,closed.3);
        assert_eq!(cancelled.4,0);
    }
}

#[test]
fn basic_ui_native_overflow_tooltip_only_on_hover_and_clipped_caption(){
    use egui::{Event,Key,Modifiers};
    let screen=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(900.0,450.0));
    let long="A very long dropdown caption mixed 123456789";
    let key=|key,pressed|Event::Key{key,physical_key:Some(key),pressed,repeat:false,modifiers:Modifiers::NONE};
    for dpi in [1.0_f32,1.25,1.5]{
        let ctx=test_context();
        let mut time=0.0;
        let mut draw=|events:Vec<Event>,width:f32|{
            time+=0.6;
            let mut raw=egui::RawInput{screen_rect:Some(screen),events,focused:true,time:Some(time),..Default::default()};
            raw.viewports.get_mut(&raw.viewport_id).unwrap().native_pixels_per_point=Some(dpi);
            let mut measured=None;
            let output=ctx.run(raw,|ctx|{
                crate::overlay::begin_frame(ctx);
                egui::CentralPanel::default().show(ctx,|ui|{
                    let prev=crate::button::action_with_min_width(ui,"Previous",theme::ButtonRole::Standard,true,120.0);
                    let owner=crate::dropdown::management_dropdown(ui,long,width,true,|_|{});
                    let neighbor=ui.allocate_exact_size(Vec2::new(80.0,20.0),egui::Sense::hover()).0;
                    measured=Some((prev.id,owner.id,owner.rect,neighbor));
                });
                crate::overlay::finish_frame(ctx);
            });
            let painted=crate::ui_test_support::painted_labels(&output,screen);
            let owner_rect=measured.unwrap().2;
            let rects=painted.iter().filter(|label|label.text==long&&(width>300.0||!owner_rect.contains_rect(label.ink))).map(|label|label.ink).collect::<Vec<_>>();
            (measured.unwrap(),rects,ctx.memory(|m|m.focused()))
        };
        let _=draw(vec![],130.0);
        let base=draw(vec![],130.0);
        assert!(base.1.is_empty(),"unhovered clipped full caption should not paint a tooltip");
        ctx.memory_mut(|m|m.request_focus(base.0.0));
        let _=draw(vec![],130.0);
        let _=draw(vec![key(Key::Tab,true)],130.0);
        let focused=draw(vec![key(Key::Tab,false)],130.0);
        assert_eq!(focused.2,Some(base.0.1));
        // Current approved component has hover-only overflow feedback;
        // keyboard focus alone is observed, not a new tooltip policy.
        let keyboard=draw(vec![],130.0);
        assert!(keyboard.1.is_empty());
        let pos=base.0.2.center();
        let _=draw(vec![Event::PointerMoved(pos)],130.0);
        let _=draw(vec![],130.0);
        let hover=draw(vec![],130.0);
        assert_eq!(hover.1.len(),1,"clipped caption should show exactly one full tooltip");
        assert_eq!(hover.0,base.0,"tooltip moved trigger or neighboring control");
        let away=draw(vec![Event::PointerMoved(egui::pos2(800.0,350.0))],130.0);
        assert!(away.1.is_empty(),"tooltip remains after pointer leaves");
        let fit=draw(vec![],560.0);
        let pos=fit.0.2.center();
        let _=draw(vec![Event::PointerMoved(pos)],560.0);
        let _=draw(vec![],560.0);
        let hovered_fit=draw(vec![],560.0);
        assert_eq!(hovered_fit.1.len(),1,"fitting text should only have its original caption");
        assert!(fit.0.2.contains_rect(hovered_fit.1[0]));
    }
}
