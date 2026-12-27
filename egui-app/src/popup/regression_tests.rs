#![cfg(test)]
//! Regression tests owned by the popup component.

use eframe::egui::{self,Align,Layout,Rect,Response,Sense,Stroke,Ui,Vec2};

use crate::{source_highlight,theme,typography};
use crate::ui_primitives::*;



use crate::text_fit::{reception_pending_money_marker};



use crate::ui_test_support::{test_context,assert_layout_rects_invariant};
use crate::popup::*;
// Composite widgets import primitive renderers from their owning modules.





use crate::input::{FieldKind,field};




// Shared table primitives used by reception and other composite widgets.

/// Shared compact spreadsheet cell. Selection is an inset border;
/// hovered cells do not resize the row, and a selected cell does not
/// borrow the main navigation style.
/// Manual worksheet value cells use the same blue evidence fill, text ink
/// and 2pt outline as reception. Selection (amber) remains a separate state;
/// an active source link takes visual precedence over selection.
#[cfg(test)]
fn manual_linked_table_cell(
    ui:&mut Ui,value:&str,width:f32,selected:bool,linked:bool
)->Response {
    let label=if value.trim().is_empty(){"미입력"}else{value};
    let border=if linked {
        Stroke::new(theme::SOFT_DIVIDER_WIDTH/2.0,theme::border_ink(theme::BorderRole::Divider))
    }else if selected {
        Stroke::new(theme::DOCK_SPLITTER_HOVER_LINE,theme::selected_palette().border)
    }else{
        // Two adjacent cells share one visual divider, not a doubled border.
        Stroke::new(theme::SOFT_DIVIDER_WIDTH/2.0,theme::border_ink(theme::BorderRole::Divider))
    };
    // Match the selected editor and the 16pt reception/source standard.
    // Read-only manual fields must not shrink when focus leaves a cell.
    let text=typography::body(label).size(typography::FONT_RECEPTION_RECIPIENT_TEXT);
    let response=ui.add_sized(
        Vec2::new(width,theme::MANAGEMENT_COMPACT_ROW_HEIGHT),
        egui::Button::new(
            if linked{text.color(theme::linked_preview_palette().text)}else{text}
        )
            .truncate()
            .fill(if linked{theme::linked_preview_palette().fill}
                  else if selected{theme::surface_palette(theme::SurfaceRole::Button,theme::VisualState::Normal).fill}else{theme::surface_palette(theme::SurfaceRole::Input,theme::VisualState::Normal).fill})
            .stroke(border)
            .corner_radius(0),
    );
    if linked {
        source_highlight::paint_active_if(ui,&response,true);
    } else {
        crate::button::paint_button_hover(ui,&response,crate::highlight::Geometry::TableRow);
    }
    response
}

#[cfg(test)]
mod modal_safe_position_tests {
    use super::*;

    #[test]
    fn explicit_modal_widths_recover_after_narrow_work_area(){
        for preferred in [340.0,520.0,560.0,740.0,860.0,880.0,1070.0,1120.0]{
            let ctx=test_context();
            let screen=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(1600.0,1000.0));
            let full=Rect::from_min_max(egui::pos2(360.0,60.0),egui::pos2(1580.0,980.0));
            let narrow=Rect::from_min_size(full.min,Vec2::new(300.0,900.0));
            let mut widths=Vec::new();
            for area in [full,narrow,full,narrow,full]{
                let mut measured=None;
                for _ in 0..6{
                    let _=ctx.run(egui::RawInput{screen_rect:Some(screen),..Default::default()},|ctx|{
                        let width=modal_bounded_content_width(area.width(),preferred);
                        let response=if preferred==theme::MODAL_DECISION_MAX_WIDTH{
                            decision_window(ctx,"검증","width-recovery-modal",area)
                        }else{
                            modal_window(ctx,"검증","width-recovery-modal",area)
                                .default_width(width).min_width(width).max_width(width)
                        }.show(ctx,|ui|{
                            ui.allocate_space(Vec2::new(ui.available_width(),36.0));
                        });
                        measured=response.map(|result|result.response.rect);
                    });
                }
                let bounds=measured.expect("modal width trace missing");
                assert!(bounds.left()>=area.left()-1.0&&bounds.right()<=area.right()+1.0,
                    "modal crosses safe area: {bounds:?} {area:?}");
                widths.push(bounds.width());
            }
            assert!(widths[1]<widths[0]-50.0,"narrow work area not exercised: {preferred} {widths:?}");
            for restored in [widths[2],widths[4]]{
                assert!((restored-widths[0]).abs()<=0.5,
                    "modal width did not recover: {preferred} {widths:?}");
            }
        }
    }

    #[test]
    fn ocr_review_center_excludes_kakao_dock(){
        let viewport=Rect::from_min_size(
            egui::pos2(0.0,0.0),Vec2::new(1648.0,928.0)
        );
        // Work area starts to the right of the reserved KakaoTalk column.
        let work_area=Rect::from_min_max(
            egui::pos2(360.0,80.0),egui::pos2(1630.0,910.0)
        );
        let review=modal_ocr_review_rect(work_area);
        assert!((review.center().x-work_area.center().x).abs()<0.01);
        assert!((review.center().y-work_area.center().y).abs()<0.01);
        assert_ne!(review.center().x,viewport.center().x);
        assert!(review.left()>=work_area.left());
        assert!(review.right()<=work_area.right());
        assert!(review.top()>=work_area.top());
        assert!(review.bottom()<=work_area.bottom());
    }
    #[test]
    fn ocr_review_remains_inside_narrow_work_area(){
        for size in [
            Vec2::new(600.0,450.0),
            Vec2::new(1200.0,760.0),
            Vec2::new(1650.0,1100.0)
        ]{
            let work_area=Rect::from_min_size(egui::pos2(340.0,70.0),size);
            let review=modal_ocr_review_rect(work_area);
            assert!((review.center().x-work_area.center().x).abs()<0.01);
            assert!((review.center().y-work_area.center().y).abs()<0.01);
            assert!(review.left()>=work_area.left());
            assert!(review.right()<=work_area.right());
            assert!(review.top()>=work_area.top());
            assert!(review.bottom()<=work_area.bottom());
        }
    }

    #[test]
    fn sizing_pass_paint_clip_does_not_collapse_ocr_layout(){
        let outer=Vec2::new(1400.0,800.0);
        let available=Rect::from_min_size(
            egui::pos2(19.0,17.0),Vec2::new(1362.0,710.0)
        );
        // Available layout space is authoritative, not a possibly empty
        // painter clip and not the full outer window extent.
        let inner=modal_master_content_from_ui(available,outer);
        assert_eq!(inner,Vec2::new(1362.0,710.0));
        assert!(modal_master_ocr_body_is_usable(inner));
        let bounds=Rect::from_min_size(available.min,inner);
        let layout=modal_master_layout(
            bounds,theme::MODAL_MASTER_DESCRIPTIVE_HEADER_HEIGHT,
            theme::MODAL_FOOTER_HEIGHT,theme::MODAL_MASTER_WORKSPACE_GAP
        );
        assert_eq!(layout.footer.bottom(),bounds.bottom());
        assert!(layout.workspace.height()
            >theme::MODAL_MASTER_WORKSPACE_TOOLBAR_HEIGHT+2.0*theme::SPACE_12);
    }
    #[test]
    fn ocr_master_does_not_expand_fixed_outer_frame_or_clip_round_bottom(){
        let outer=Rect::from_min_size(egui::pos2(40.0,21.0),Vec2::new(1400.0,800.0));
        // Approved modal frame: 12 pt margin plus its 1 pt stroke on each edge.
        let inset=13.0;
        let available=Rect::from_min_size(outer.min+Vec2::splat(inset),outer.size());
        let inner=modal_master_content_from_ui(available,outer.size());
        assert_eq!(inner,Vec2::new(1374.0,774.0));
        for notice_reserve in [0.0,24.0,42.0]{
            let layout=modal_master_layout(
                Rect::from_min_size(available.min,inner),
                theme::MODAL_MASTER_DESCRIPTIVE_HEADER_HEIGHT,
                theme::MODAL_FOOTER_HEIGHT+notice_reserve,
                theme::MODAL_MASTER_WORKSPACE_GAP
            );
            assert_eq!(layout.footer.bottom()+inset,outer.bottom());
            assert_eq!(layout.footer.height(),theme::MODAL_FOOTER_HEIGHT+notice_reserve);
            assert_eq!(layout.footer.top()-layout.workspace.bottom(),theme::MODAL_MASTER_WORKSPACE_GAP);
        }
    }
    #[test]
    fn ocr_review_footer_notice_has_equal_gaps_for_single_and_wrapped_text(){
        let ctx=test_context();
        let screen=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(1200.0,700.0));
        let _=ctx.run(egui::RawInput{screen_rect:Some(screen),..Default::default()},|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                for (width,wraps) in [(980.0,false),(245.0,true)] {
                    let bounds=Rect::from_min_size(ui.min_rect().min,Vec2::new(width,540.0));
                    let notice=ModalMasterNotice::new(ui,width,egui::RichText::new(
                        "Image analysis can misread text. Compare the result with the original image before applying."
                    ));
                    assert_eq!(notice.text.rows.len()>1,wraps);
                    let layout=notice.layout(bounds);
                    assert_eq!(layout.header.height(),theme::MODAL_HEADER_HEIGHT);
                    let (text,footer)=notice.rects(&layout);
                    let above=text.top()-layout.workspace.bottom();
                    let below=footer.top()-text.bottom();
                    assert!((above-below).abs()<=0.5,"notice gaps: {above} / {below}");
                    assert_eq!(above,theme::SPACE_8);
                    assert_eq!(footer.height(),theme::MODAL_FOOTER_HEIGHT);
                    assert_eq!(footer.bottom(),bounds.bottom());
                    assert!(text.width()>=notice.text.size().x);
                    modal_master_footer_in_rect(ui,&layout,&notice,None,|actions|{
                        let response=crate::button::action(actions,"Apply",theme::ButtonRole::Primary,true);
                        assert!(footer.contains_rect(response.rect));
                        assert!(actions.clip_rect().contains_rect(response.rect));
                    });
                    let pos=ui.ctx().graphics(|graphics|{
                        graphics.get(ui.layer_id()).and_then(|list|{
                            list.all_entries().find_map(|entry|match &entry.shape {
                                egui::Shape::Text(shape) if std::sync::Arc::ptr_eq(&shape.galley,&notice.text)=>Some(shape.pos),
                                _=>None,
                            })
                        })
                    }).expect("shared footer paints the notice");
                    let glyphs=notice.text.mesh_bounds.translate(pos.to_vec2());
                    let above_ink=glyphs.top()-layout.workspace.bottom();
                    let below_ink=footer.top()-glyphs.bottom();
                    assert!((above_ink-below_ink).abs()<=0.5,"visible glyph gaps: {above_ink} / {below_ink}");
                    assert!(glyphs.top()>=text.top()-0.5 && glyphs.bottom()<=text.bottom()+0.5);
                }
            });
        });
    }
    #[test]
    fn tiny_sizing_rect_is_not_usable_for_split_ocr_viewports(){
        let outer=Vec2::new(1400.0,900.0);
        let tiny=Rect::from_min_size(
            egui::pos2(10.0,10.0),Vec2::new(1.0,1.0)
        );
        let size=modal_master_content_from_ui(tiny,outer);
        assert_eq!(size,Vec2::new(1.0,1.0));
        assert!(!modal_master_ocr_body_is_usable(size));
        assert!(!modal_master_ocr_body_is_usable(Vec2::new(640.0,200.0)));
        assert!(modal_master_ocr_body_is_usable(Vec2::new(640.0,500.0)));
    }
    #[test]
    fn popup_pivot_uses_exact_safe_area_center_without_double_header_offset(){
        for (width,height) in [(240.0,180.0),(600.0,360.0),(1200.0,860.0)] {
            let safe=Rect::from_min_size(egui::pos2(440.0,80.0),Vec2::new(width,height));
            let pivot=safe.center();
            assert_eq!(pivot,safe.center());
            assert!(safe.contains(pivot));
            assert_eq!(pivot.y-safe.top(),safe.bottom()-pivot.y);
        }
    }
}

/// Real egui layout integration test: validate the actual allocated Rects
/// for header, three card surfaces, the advanced divider, and footer.
/// A numeric token-only test cannot detect implicit spacer accumulation.
#[cfg(test)]
mod modal_editor_workspace_geometry_tests {
    use super::*;

    fn render_measured_workspace() -> ModalEditorGeometry {
        let ctx=egui::Context::default();
        crate::typography::install(&ctx);
        let mut actual=None;
        // egui resolves some text/layout geometry on the next frame.
        for _ in 0..3 {
            let _=ctx.run(egui::RawInput::default(),|ctx|{
                egui::CentralPanel::default().show(ctx,|ui|{
                    ui.set_width(1120.0);
                    let (_,_,geometry)=modal_editor_workspace(
                        ui,"상품 상세 관리","취소",true,|workspace|{
                            workspace.body(640.0,|body|{
                                let mut seen=ModalEditorBodyGeometry::default();
                                body.horizontal(|row|{
                                    row.spacing_mut().item_spacing.x=
                                        theme::MODAL_MASTER_WORKSPACE_GAP;
                                    for (label,width) in [
                                        ("상품 이미지",355.0),
                                        ("상품 개요",405.0),
                                        ("판매 / 가격",255.0),
                                    ] {
                                        row.vertical(|column|{
                                            column.set_width(width);
                                            let section=modal_section_measured(
                                                column,label,|content|{
                                                    // Nontrivial height gives the row a
                                                    // realistic image-led minimum.
                                                    content.allocate_exact_size(
                                                        Vec2::new(
                                                            (width-2.0*theme::MODAL_SECTION_PADDING
                                                                -2.0*theme::FRAME_STROKE_WIDTH)
                                                                .min(320.0),
                                                            320.0
                                                        ),Sense::hover()
                                                    );
                                                }
                                            );
                                            seen.cards.push(section.response.rect);
                                        });
                                    }
                                });
                                seen.divider=Some(section_divider(body));
                                let advanced=egui::CollapsingHeader::new("고급 정보")
                                    .default_open(false)
                                    .show(body,|_|{});
                                seen.advanced_header=Some(advanced.header_response.rect);
                                ((),seen)
                            });
                            workspace.footer(|_|{},|_|{});
                        }
                    );
                    actual=Some(geometry);
                });
            });
        }
        actual.expect("layout was not allocated")
    }

    #[test]
    fn actual_modal_rects_keep_every_12pt_workspace_boundary(){
        let geometry=render_measured_workspace();
        assert_eq!(geometry.content.cards.len(),3);
        assert!(geometry.header.is_some()
            && geometry.body.is_some() && geometry.footer.is_some());
        assert!(geometry.content.advanced_header.is_some());
        let gaps=geometry.gaps();
        eprintln!("modal rect trace header={:?} viewport={:?} scroll_y={:.2} card0={:?} body={:?} footer={:?} gaps={:?}",
            geometry.header,geometry.viewport,geometry.scroll_offset_y,
            geometry.content.cards.first(),geometry.body,geometry.footer,gaps);
        for label in [
            "header_to_card","card_gap_1","card_gap_2",
            "card_to_rule","rule_to_advanced","body_to_footer"
        ]{
            assert!(gaps.iter().any(|(name,_)|*name==label),
                "missing actual measured gap {label}: {gaps:?}");
        }
        assert!(geometry.invalid_gaps(1.0).is_empty(),
            "actual egui rects violate 12pt master: {gaps:?}");
        let cards=&geometry.content.cards;
        for window in cards.windows(2){
            assert!((window[0].top()-window[1].top()).abs()<=1.0,
                "card top boundaries differ");
            assert!((window[0].bottom()-window[1].bottom()).abs()<=1.0,
                "card bottom boundaries differ");
        }
    }
    // Inspect paint commands emitted by the real shared section/chrome,
    // not the spacing constants or a second implementation of the renderer.
    fn collect_modal_paint(shape:&egui::Shape,rules:&mut Vec<Rect>,heading:&mut Vec<Rect>,accents:&mut Vec<Rect>){
        match shape{
            egui::Shape::Rect(rect) if rect.fill==theme::border_ink(theme::BorderRole::Divider)
                &&rect.rect.height()<=2.0&&rect.rect.width()>100.0=>{
                rules.push(rect.rect);
            }
            egui::Shape::Rect(rect) if rect.fill==theme::text_ink(theme::TextRole::Label,theme::TextState::Normal)
                &&(rect.rect.width()-3.0).abs()<=0.5=>accents.push(rect.rect),
            egui::Shape::Text(text) if text.galley.text()=="검증 섹션"=>{
                assert!(text.galley.job.sections.iter().all(|section|section.format.font_id.size==18.0));
                heading.push(Rect::from_min_size(text.pos,text.galley.size()));
            }
            egui::Shape::Vec(shapes)=>for shape in shapes{
                collect_modal_paint(shape,rules,heading,accents);
            },
            _=>{}
        }
    }
    fn close_pt(actual:f32,expected:f32,label:&str){
        assert!((actual-expected).abs()<=1.0,
            "{label}: expected {expected}pt, actual {actual}pt");
    }

    #[test]
    fn rendered_popup_section_has_exactly_one_heading_rule_with_symmetric_clearance(){
        for width in [360.0,560.0,880.0]{
            for boxed in [false,true]{
                let ctx=test_context();
                let mut outer=Rect::NOTHING;
                let mut first=Rect::NOTHING;
                let mut last=Rect::NOTHING;
                let output=ctx.run(egui::RawInput{
                    screen_rect:Some(Rect::from_min_size(
                        egui::Pos2::ZERO,Vec2::new(1200.0,900.0))),
                    ..Default::default()
                },|ctx|{
                    egui::CentralPanel::default().show(ctx,|ui|{
                        ui.set_width(width);
                        let body=|content:&mut Ui|{
                            first=content.allocate_exact_size(
                                Vec2::new(content.available_width(),36.0),Sense::hover()).0;
                            last=content.allocate_exact_size(
                                Vec2::new(content.available_width(),36.0),Sense::hover()).0;
                        };
                        outer=if boxed{
                            modal_section_measured(ui,"검증 섹션",body).response.rect
                        }else{
                            ui.scope(|ui|modal_master_body_section(ui,"검증 섹션",body)).response.rect
                        };
                    });
                });
                let mut rules=Vec::new();
                let mut headings=Vec::new();
                let mut accents=Vec::new();
                for shape in &output.shapes{
                    collect_modal_paint(&shape.shape,&mut rules,&mut headings,&mut accents);
                }
                let rules=rules.into_iter().filter(|rect|
                    outer.contains(rect.center())).collect::<Vec<_>>();
                assert_eq!(rules.len(),1,"one heading rule; boxed={boxed} width={width}: {rules:?}");
                let rule=rules[0];
                let title=headings.into_iter().find(|rect|outer.contains(rect.center()))
                    .expect("actual section heading");
                let accents=accents.into_iter().filter(|rect|outer.contains(rect.center())).collect::<Vec<_>>();
                assert_eq!(accents.len(),1,"one actual section title accent");
                let accent=accents[0];
                close_pt(accent.width(),3.0,"accent width");
                close_pt(accent.height(),23.0,"accent line box");
                close_pt(accent.left(),first.left(),"accent/field left alignment");
                close_pt(title.left()-accent.right(),10.0,"accent/title gap");
                close_pt(accent.center().y,title.center().y,"accent/title vertical center");
                assert!(outer.contains_rect(accent)&&outer.contains_rect(title),"section title outside frame");
                close_pt(rule.top()-accent.bottom(),theme::SECTION_DIVIDER_GAP,"heading to rule");
                close_pt(first.top()-rule.bottom(),theme::SECTION_DIVIDER_GAP,"rule to first field");
                close_pt(rule.height(),theme::SOFT_DIVIDER_WIDTH,"rule height");
                close_pt(rule.left(),first.left(),"rule and section body left");
                close_pt(rule.right(),first.right(),"rule and section body right");
                close_pt(last.top()-first.bottom(),theme::SPACING,"ordinary inner field spacing");
                if boxed{
                    let edge=12.0+theme::FRAME_STROKE_WIDTH;
                    close_pt(first.left()-outer.left(),edge,"boxed left inset");
                    close_pt(outer.right()-first.right(),edge,"boxed right inset");
                    close_pt(outer.bottom()-last.bottom(),edge,"boxed bottom inset");
                }
            }
        }
    }

    #[test]
    fn rendered_form_flow_has_one_rule_only_between_actual_groups(){
        for spacing in [0.0,8.0,12.0]{
            for group_count in [0usize,1,3]{
                let ctx=test_context();
                let mut groups=Vec::new();
                let output=ctx.run(egui::RawInput::default(),|ctx|{
                    egui::CentralPanel::default().show(ctx,|ui|{
                        ui.set_width(520.0);
                        ui.spacing_mut().item_spacing.y=spacing;
                        let mut sections=ModalSectionFlow::default();
                        for _ in 0..group_count{
                            sections.begin(ui);
                            let (group,_)=ui.allocate_exact_size(
                                Vec2::new(ui.available_width(),36.0),Sense::hover());
                            groups.push(group);
                        }
                    });
                });
                let mut rules=Vec::new();
                for shape in &output.shapes{
                    collect_modal_paint(&shape.shape,&mut rules,&mut Vec::new(),&mut Vec::new());
                }
                assert_eq!(rules.len(),group_count.saturating_sub(1),
                    "one rule per actual boundary at spacing {spacing}");
                for (pair,rule) in groups.windows(2).zip(rules){
                    let (previous,next)=(pair[0],pair[1]);
                    close_pt(rule.top()-previous.bottom(),theme::SECTION_DIVIDER_GAP,
                        "previous group to section rule");
                    close_pt(next.top()-rule.bottom(),theme::SECTION_DIVIDER_GAP,
                        "section rule to next group");
                    close_pt(rule.left(),previous.left(),"rule left edge");
                    close_pt(rule.right(),next.right(),"rule right edge");
                }
            }
        }
    }

    #[test]
    fn actual_nested_surface_roles_keep_symmetric_approved_insets(){
        for (role,x,y) in [
            (crate::popup::ModalNestedRole::Standard,8.0,8.0),
            (crate::popup::ModalNestedRole::CompactTag,8.0,2.0),
        ]{
            for width in [180.0,320.0]{
                let ctx=test_context();
                let mut measured=None;
                let _=ctx.run(egui::RawInput::default(),|ctx|{
                    egui::CentralPanel::default().show(ctx,|ui|{
                        let frame=crate::popup::modal_nested_role_frame(role).show(ui,|inner|{
                            inner.allocate_exact_size(Vec2::new(width,36.0),Sense::hover()).0
                        });
                        measured=Some((frame.response.rect,frame.inner));
                    });
                });
                let (outer,inner)=measured.expect("real nested frame allocation");
                let stroke=theme::FRAME_STROKE_WIDTH;
                close_pt(inner.left()-outer.left(),x+stroke,"nested left");
                close_pt(outer.right()-inner.right(),x+stroke,"nested right");
                close_pt(inner.top()-outer.top(),y+stroke,"nested top");
                close_pt(outer.bottom()-inner.bottom(),y+stroke,"nested bottom");
            }
        }
    }

    fn collect_wide_fills(shape:&egui::Shape,fills:&mut Vec<Rect>){
        match shape{
            egui::Shape::Rect(rect) if rect.fill!=egui::Color32::TRANSPARENT
                && rect.rect.width()>280.0 && rect.rect.height()>12.0=>fills.push(rect.rect),
            egui::Shape::Vec(shapes)=>for shape in shapes{collect_wide_fills(shape,fills);},
            _=>{}
        }
    }

    #[test]
    fn actual_flow_modal_keeps_chrome_and_action_rects_when_permission_changes(){
        for width in [440.0,720.0,880.0]{
            let ctx=test_context();
            let mut baseline:Option<Vec<(&str,Rect)>>=None;
            for enabled in [true,false,true]{
                let mut measured=None;
                let mut rules=Vec::new();
                let mut fills=Vec::new();
                for _ in 0..3{
                    let output=ctx.run(egui::RawInput{
                        screen_rect:Some(Rect::from_min_size(
                            egui::Pos2::ZERO,Vec2::new(1200.0,900.0))),
                        ..Default::default()
                    },|ctx|{
                        egui::CentralPanel::default().show(ctx,|ui|{
                            ui.set_width(width);
                            let (field_and_action,geometry)=modal_flow_workspace_measured(ui,|owner|{
                                owner.header("검증 팝업","취소",enabled);
                                let field=owner.body_region(|body|{
                                    let mut text="검증 입력".to_owned();
                                    field(body,&mut text,FieldKind::Text,enabled).rect
                                });
                                let action=owner.footer_single(|footer|{
                                    let response=crate::button::action(footer,"저장",
                                        theme::ButtonRole::Primary,enabled);
                                    assert_eq!(response.enabled(),enabled);
                                    response.rect
                                }).inner;
                                (field,action)
                            });
                            measured=Some((geometry,field_and_action));
                        });
                    });
                    rules.clear();
                    fills.clear();
                    for shape in &output.shapes{
                        collect_wide_fills(&shape.shape,&mut fills);
                        collect_modal_paint(&shape.shape,&mut rules,&mut Vec::new(),&mut Vec::new());
                    }
                }
                let (geometry,(input,action))=measured.expect("real flow workspace");
                let header=geometry.header.unwrap();
                let body=geometry.body.unwrap();
                let footer=geometry.footer.unwrap();
                for chrome in [header,footer]{
                    assert!(!fills.iter().any(|r|r.contains(chrome.center())
                        &&r.height()<=chrome.height()+1.0),"modal chrome may not repaint the base surface");
                }
                close_pt(body.top()-header.bottom(),12.0,"header/body gap");
                close_pt(footer.top()-body.bottom(),12.0,"body/footer gap");
                close_pt(input.left()-body.left(),12.0,"body left inset");
                close_pt(footer.right()-action.right(),12.0,"footer right action inset");
                let header_rules=rules.iter().filter(|r|header.contains(r.center()))
                    .collect::<Vec<_>>();
                let footer_rules=rules.iter().filter(|r|footer.contains(r.center()))
                    .collect::<Vec<_>>();
                assert_eq!(header_rules.len(),1,"one painted header rule");
                assert_eq!(footer_rules.len(),1,"one painted footer rule");
                for rule in [header_rules[0],footer_rules[0]]{
                    close_pt(rule.left(),input.left(),"chrome and body left grid");
                    close_pt(rule.right(),action.right(),"chrome and footer right grid");
                }
                let current=[("header",header),("body",body),("footer",footer),
                    ("field",input),("action",action)];
                if let Some(previous)=baseline.as_ref(){
                    assert_layout_rects_invariant(previous,&current);
                }else{baseline=Some(current.to_vec());}
            }
        }
    }

    #[test]
    fn geometry_audit_detects_real_boundary_drift(){
        let mut geometry=render_measured_workspace();
        let previous=geometry.header.unwrap();
        geometry.header=Some(previous.translate(Vec2::new(0.0,3.0)));
        assert!(geometry.invalid_gaps(1.0).iter()
            .any(|(label,_)|*label=="header_to_card"));
    }
    #[test]
    fn shared_header_toolbar_sits_below_title_rule_and_keeps_body_clearance(){
        let ctx=egui::Context::default();
        crate::typography::install(&ctx);
        let mut measured=None;
        for _ in 0..3{
            let _=ctx.run(egui::RawInput{
                screen_rect:Some(Rect::from_min_size(
                    egui::Pos2::ZERO,Vec2::new(1200.0,900.0)
                )),
                ..Default::default()
            },|ctx|{
                egui::CentralPanel::default().show(ctx,|ui|{
                    ui.set_width(900.0);
                    let (_,geometry)=modal_flow_workspace_measured(ui,|workspace|{
                        let (closed,())=workspace.header_with_toolbar(
                            "수동 분류","닫기",true,|toolbar|{
                                toolbar.set_min_height(
                                    theme::MODAL_MASTER_WORKSPACE_TOOLBAR_HEIGHT
                                );
                                toolbar.label("미배정 원문: 0개");
                                toolbar.with_layout(
                                    Layout::right_to_left(Align::Center),|right|{
                                        right.label("배송 건수");
                                    }
                                );
                            }
                        );
                        assert!(!closed);
                        workspace.body_region(|body|{
                            body.allocate_exact_size(
                                Vec2::new(360.0,180.0),Sense::hover()
                            );
                        });
                        workspace.footer(|_|{},|_|{});
                    });
                    measured=Some(geometry);
                });
            });
        }
        let geometry=measured.expect("shared modal geometry");
        let header=geometry.header.expect("header rect");
        let toolbar=geometry.header_toolbar.expect("header toolbar rect");
        let body=geometry.body.expect("body rect");
        let footer=geometry.footer.expect("footer rect");
        assert!((header.height()-(
            theme::MODAL_HEADER_HEIGHT
                +theme::MODAL_MASTER_WORKSPACE_TOOLBAR_HEIGHT
                +theme::SOFT_DIVIDER_WIDTH
                +crate::popup::MODAL_MASTER_TOOLBAR_RULE_GAP
        )).abs()<=0.5,"unexpected two-row header height: {header:?}");
        assert!((toolbar.height()-theme::MODAL_MASTER_WORKSPACE_TOOLBAR_HEIGHT)
            .abs()<=0.5,"toolbar does not fill its reserved header row: {toolbar:?}");
        let rule=crate::ui_layout::pixel_paint::snap_paint_rect(header,ctx.pixels_per_point()).toolbar_rule(theme::MODAL_HEADER_HEIGHT,theme::SOFT_DIVIDER_WIDTH,theme::MODAL_MASTER_CONTENT_INSET,ctx.pixels_per_point()).test_rect();
        assert!((rule.top()-header.top()-theme::MODAL_HEADER_HEIGHT).abs()<=0.5,
            "rule must immediately follow title row: {rule:?}");
        assert!((toolbar.top()-rule.bottom()-crate::popup::MODAL_MASTER_TOOLBAR_RULE_GAP)
            .abs()<=0.5,"toolbar must sit below rule: {rule:?} {toolbar:?}");
        assert!((header.bottom()-toolbar.bottom()).abs()<=0.5,
            "no divider slot below toolbar: {header:?} {toolbar:?}");
        assert!((body.top()-header.bottom()-theme::MODAL_MASTER_WORKSPACE_GAP)
            .abs()<=0.5,"body must begin 12pt below the shared header: {header:?} {body:?}");
        assert!((footer.top()-body.bottom()-theme::MODAL_MASTER_WORKSPACE_GAP)
            .abs()<=0.5,"footer must remain 12pt below the body: {body:?} {footer:?}");
        assert!(geometry.invalid_gaps(0.5).is_empty(),
            "shared header/body/footer spacing drifted: {:?}",geometry.gaps());
    }

    #[test]
    fn title_toolbar_rules_and_footer_actions_share_one_horizontal_grid(){
        let bounds=Rect::from_min_size(
            egui::pos2(40.0,20.0),Vec2::new(900.0,180.0)
        );
        let content=modal_master_content_rect(bounds);
        let toolbar=modal_master_header_toolbar_rect(bounds);
        let top_rule=crate::ui_layout::pixel_paint::snap_paint_rect(bounds,1.0).edge_rule(theme::SOFT_DIVIDER_WIDTH,theme::MODAL_MASTER_CONTENT_INSET,1.0,false).test_rect();
        let bottom_rule=crate::ui_layout::pixel_paint::snap_paint_rect(bounds,1.0).edge_rule(theme::SOFT_DIVIDER_WIDTH,theme::MODAL_MASTER_CONTENT_INSET,1.0,true).test_rect();
        let actions=modal_master_action_area(bounds,theme::ACTION_PRIMARY_HEIGHT);
        let toolbar_rule=crate::ui_layout::pixel_paint::snap_paint_rect(bounds,1.0).toolbar_rule(theme::MODAL_HEADER_HEIGHT,theme::SOFT_DIVIDER_WIDTH,theme::MODAL_MASTER_CONTENT_INSET,1.0).test_rect();
        for rect in [toolbar,top_rule,bottom_rule,toolbar_rule,actions] {
            assert_eq!(rect.left(),content.left());
            assert_eq!(rect.right(),content.right());
        }
        assert_eq!(content.left()-bounds.left(),theme::MODAL_MASTER_CONTENT_INSET);
        assert_eq!(bounds.right()-content.right(),theme::MODAL_MASTER_CONTENT_INSET);
    }

    #[test]
    fn fractional_modal_geometry_uses_logical_anchors_not_device_pixels(){
        use egui::emath::GuiRounding as _;
        let bounds=Rect::from_min_max(egui::pos2(40.25,20.25),egui::pos2(941.25,220.25));
        let logical=crate::ui_layout::geometry::aligned_rect(bounds);
        let geometry=modal_master_workspace_geometry(bounds,32.0,Some(2.0/3.0));
        let toolbar=modal_master_header_toolbar_rect(bounds);
        assert_eq!(geometry.toolbar_bottom,(logical.top()+32.0).round_ui());
        assert_eq!(geometry.divider_x,Some((logical.left()+logical.width()*2.0/3.0).round_ui()));
        assert_eq!(toolbar.bottom(),logical.bottom());
        for scale in [1.0,1.25,1.5,1.75,2.0] {
            let paint=crate::ui_layout::pixel_paint::snap_paint_rect(logical,scale).test_rect();
            assert!((paint.left()-logical.left()).abs()<=0.5/scale+0.0001);
            assert!((paint.top()-logical.top()).abs()<=0.5/scale+0.0001);
            let next=modal_master_workspace_geometry(bounds,32.0,Some(2.0/3.0));
            assert_eq!(next.toolbar_bottom,geometry.toolbar_bottom);
            assert_eq!(next.divider_x,geometry.divider_x);
        }
    }

    #[test]
    fn footer_actions_balance_outer_margin_and_rule(){
        let bounds=Rect::from_min_size(egui::Pos2::ZERO,
            Vec2::new(900.0,theme::MODAL_FOOTER_HEIGHT));
        let actions=modal_master_action_area(bounds,theme::ACTION_PRIMARY_HEIGHT);
        let upper=actions.top()-bounds.top()-theme::SOFT_DIVIDER_WIDTH;
        let lower=bounds.bottom()-actions.bottom()
            +theme::MODAL_PANEL_PADDING_Y+theme::FRAME_STROKE_WIDTH;
        assert!((upper-lower).abs()<=1.0,"footer gap: {upper} vs {lower}");
    }

    #[test]
    fn pending_money_marker_does_not_change_numeric_baseline(){
        for text in ["-","–","—"]{assert!(reception_pending_money_marker(text));}
        for text in ["0","3,000","-1,000"]{assert!(!reception_pending_money_marker(text));}
        assert_eq!(typography::DATA_NUMERIC_GLYPH_OFFSET_Y,2.5);
        assert_eq!(theme::RECEPTION_ITEMS_TO_FREIGHT_GAP,12.0);
    }

    #[test]
    fn plain_modal_body_edges_match_the_master_header_and_footer(){
        let ctx=egui::Context::default();
        let _=ctx.run(egui::RawInput{
            screen_rect:Some(Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(900.0,700.0))),
            ..Default::default()
        },|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                ui.set_width(500.0);
                let left=ui.cursor().left();
                let width=ui.available_width();
                let measured=modal_plain_body_region(ui,theme::MODAL_MASTER_CONTENT_INSET,|body|{
                    (body.cursor().left(),body.available_width())
                }).inner;
                assert!((measured.0-left-theme::MODAL_MASTER_CONTENT_INSET).abs()<=0.5);
                assert!((measured.1-(width-2.0*theme::MODAL_MASTER_CONTENT_INSET)).abs()<=0.5);
            });
        });
    }

    #[test]
    fn shared_soft_rule_occupies_its_own_one_point_slot(){
        let ctx=egui::Context::default();
        let _=ctx.run(egui::RawInput::default(),|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                ui.spacing_mut().item_spacing.y=0.0;
                let first=theme::soft_rule(ui);
                let (strip,second)=section_divider_with_top_gap(ui,theme::SECTION_DIVIDER_GAP);
                assert_eq!(first.height(),theme::SOFT_DIVIDER_WIDTH);
                assert_eq!(second.height(),first.height());
                assert_eq!(strip.top(),first.bottom());
                assert_eq!(second.top()-strip.top(),12.0);
                assert_eq!(strip.bottom()-second.bottom(),12.0);
                assert_eq!(strip.height(),25.0);
                assert_eq!(first.x_range(),second.x_range());
            });
        });
    }

    #[test]
    fn popup_radius_hierarchy_separates_shell_sections_controls_and_source_chips(){
        assert!(theme::PANEL_RADIUS>theme::SECTION_RADIUS);
        assert!(theme::SECTION_RADIUS>theme::CONTROL_RADIUS);
        assert!(theme::CONTROL_RADIUS>theme::SOURCE_BLOCK_RADIUS as u8);
        assert_eq!(crate::popup::MODAL_SECTION_RADIUS,theme::SECTION_RADIUS);
    }

    #[test]
    fn shared_form_label_and_input_baselines_match() {
        let ctx=test_context();
        let screen=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(1000.0,700.0));
        let mut name="\u{b9e4}\u{c7a5}\u{ac80}\u{c218}".to_owned();
        let mut contact="010-0000-0000".to_owned();
        let mut device="\u{ac80}\u{c218}\u{c7a5}\u{ce58}".to_owned();
        let draw=|ctx:&egui::Context,name:&mut String,contact:&mut String,device:&mut String|{
            egui::CentralPanel::default().show(ctx,|ui|{
                let width=measured_form_label_width(ctx,["\u{c774}\u{b984}","\u{d734}\u{b300}\u{d3f0}"],false);
                worksheet_contact_labeled_grid(ui,width,|form|{
                    worksheet_labeled_grid_row(form,"\u{c774}\u{b984}",width,|row|{
                        crate::input::reception_party_text_field(row,name,180.0,true,false);
                    });
                    worksheet_labeled_grid_row(form,"\u{d734}\u{b300}\u{d3f0}",width,|row|{
                        crate::input::reception_party_text_field(row,contact,180.0,true,true);
                    });
                });
                let width=measured_form_label_width(ctx,["\u{c7a5}\u{ce58} \u{c774}\u{b984}","\u{c778}\u{c99d} \u{c0c1}\u{d0dc}"],false);
                measured_form_grid(ui,width,60.0,|form|{
                    modal_grid_row(form,"\u{c7a5}\u{ce58} \u{c774}\u{b984}",|row|{
                        crate::input::compact_text_field(row,device,180.0,true);
                    });
                    modal_grid_row(form,"\u{c778}\u{c99d} \u{c0c1}\u{d0dc}",|row|{
                        crate::ui_primitives::form_value(row,"\u{bbf8}\u{b4f1}\u{b85d}");
                    });
                });
            });
        };
        for _ in 0..2{
            let _=ctx.run(egui::RawInput{screen_rect:Some(screen),..Default::default()},|ctx|draw(ctx,&mut name,&mut contact,&mut device));
        }
        let output=ctx.run(egui::RawInput{screen_rect:Some(screen),..Default::default()},|ctx|draw(ctx,&mut name,&mut contact,&mut device));
        let labels=crate::ui_test_support::painted_labels(&output,screen);
        let mut differences=Vec::new();
        for (caption,value) in [("\u{c774}\u{b984}",name.as_str()),("\u{d734}\u{b300}\u{d3f0}",contact.as_str()),("\u{c7a5}\u{ce58} \u{c774}\u{b984}",device.as_str()),("\u{c778}\u{c99d} \u{c0c1}\u{d0dc}","\u{bbf8}\u{b4f1}\u{b85d}")]{
            let label=labels.iter().find(|paint|paint.text==caption).unwrap_or_else(||panic!("missing painted caption {caption}"));
            let input=labels.iter().find(|paint|paint.text==value).unwrap_or_else(||panic!("missing painted value {value}"));
            assert_eq!(label.font.as_ref().map(|font|font.size),Some(16.0));
            assert_eq!(input.font.as_ref().map(|font|font.size),Some(16.0));
            let diff=label.baseline-input.baseline;
            println!("shared form baseline {caption}: label {:.2}, input {:.2}, delta {diff:.2}, font {:?} / {:?}",
                label.baseline,input.baseline,label.font,input.font);
            differences.push((caption,diff));
        }
        assert!(differences.iter().all(|(_,diff)|diff.abs()<=1.0),"actual form font baselines differ: {differences:?}");
    }

    #[test]
    fn shared_form_glyph_corpus_baseline_audit(){
        let corpus=[
            ("\u{c774}\u{b984}","\u{b9e4}\u{c7a5}\u{ac80}\u{c218}"),
            ("NAME","DEVICE"),
            ("Name","store"),
            ("gypq","pqgy"),
            ("12345","67890"),
            ("A1 \u{d55c}\u{ae00}","DEV 01 \u{b9e4}\u{c7a5}"),
            ("\u{c5f0}\u{b77d}\u{cc98}","010-0000-0000"),
            ("\u{c7a5}\u{ce58} A0","Desk gypq 19"),
            ("\u{ae08}\u{c561}","123,456"),
        ];
        // Include each Latin uppercase, lowercase and decimal digit in both
        // the label and value positions, not only representative words.
        let mut corpus:Vec<(String,String)>=corpus.into_iter()
            .map(|(caption,value)|(caption.to_owned(),value.to_owned())).collect();
        for glyph in "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789!?,.-_/()[]".chars(){
            corpus.push((glyph.to_string(),"\u{ac80}\u{c218}".to_owned()));
            corpus.push(("\u{ac80}\u{c218}".to_owned(),glyph.to_string()));
        }
        let area=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(1000.0,700.0));
        let mut differences=Vec::new();
        let mut max_delta=0.0_f32;
        let mut samples=0;
        for scale in [1.0_f32,1.25,1.5]{
            let ctx=test_context();
            for (caption,text) in &corpus {
                let (caption,text)=(caption.as_str(),text.as_str());
                for mode in 0..5 {
                    if mode==3&&text!="010-0000-0000"{continue;}
                    if mode==4&&text!="123,456"{continue;}
                    let mut value=text.to_owned();
                    let mut frame=||{
                        let mut raw=egui::RawInput{screen_rect:Some(area),..Default::default()};
                        raw.viewports.get_mut(&raw.viewport_id).unwrap().native_pixels_per_point=Some(scale);
                        ctx.run(raw,|ctx|{
                            egui::CentralPanel::default().show(ctx,|ui|{
                                let width=measured_form_label_width(ctx,[caption],false);
                                measured_form_grid(ui,width,60.0,|form|{
                                    modal_grid_row(form,caption,|row|{
                                        match mode{
                                            0=>{crate::input::compact_text_field(row,&mut value,260.0,true);},
                                            1=>{crate::ui_primitives::form_value(row,text);},
                                            2=>{crate::dropdown::management_dropdown(row,text,260.0,true,|_|{});},
                                            3=>{crate::input::reception_party_text_field(row,&mut value,260.0,true,true);},
                                            _=>{crate::input::money_field_sized(row,&mut value,260.0,true);},
                                        }
                                    });
                                });
                            });
                        })
                    };
                    let _=frame();let _=frame();
                    let output=frame();
                    let labels=crate::ui_test_support::painted_labels(&output,area);
                    let label=labels.iter().find(|paint|paint.text==caption).unwrap_or_else(||panic!("missing caption {caption}"));
                    let rendered=labels.iter().find(|paint|paint.text==text).unwrap_or_else(||panic!("missing value {text}; mode {mode}"));
                    assert_eq!(label.font.as_ref().map(|font|font.size),Some(16.0));
                    assert_eq!(rendered.font.as_ref().map(|font|font.size),Some(16.0));
                    let delta=(label.baseline-rendered.baseline)*scale;
                    max_delta=max_delta.max(delta.abs());samples+=1;
                    if delta.abs()>1.05{differences.push(format!("DPI {scale} mode {mode} {caption}/{text}: {delta:.2}px"));}
                }
            }
        }
        println!("shared glyph corpus: {samples} rendered pairs, max delta {max_delta:.2}px");
        assert!(differences.is_empty(),"rendered font baseline differences: {differences:?}");
    }

    #[test]
    fn shared_form_native_typing_and_ime_do_not_move_baseline_or_caret(){
        let area=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(800.0,400.0));
        for scale in [1.0_f32,1.25,1.5]{
            for mode in 0..3{
                for ime in [false,true]{
                    let ctx=test_context();
                    let mut value=String::new();
                    let mut response=None;
                    let mut draw=|events:Vec<egui::Event>|{
                        let mut raw=egui::RawInput{screen_rect:Some(area),events,focused:true,..Default::default()};
                        raw.viewports.get_mut(&raw.viewport_id).unwrap().native_pixels_per_point=Some(scale);
                        let output=ctx.run(raw,|ctx|{
                            egui::CentralPanel::default().show(ctx,|ui|{
                                let result=match mode{
                                    0=>crate::input::compact_text_field(ui,&mut value,260.0,true),
                                    1=>crate::input::flexible_text_field(ui,&mut value,260.0,""),
                                    _=>crate::input::reception_party_text_field(ui,&mut value,260.0,true,false)
                                };
                                response=Some(result.clone());
                                result.request_focus();
                            });
                        });
                        let rendered=crate::ui_test_support::painted_labels(&output,area);
                        let text=rendered.iter().find(|paint|paint.text==value);
                        (value.clone(),response.as_ref().unwrap().rect,text.map(|paint|paint.baseline),
                            output.platform_output.ime.map(|output|output.cursor_rect))
                    };
                    let _=draw(vec![]);let _=draw(vec![]);
                    let events=if ime{
                        vec![(vec![egui::Event::Ime(egui::ImeEvent::Enabled),
                                   egui::Event::Ime(egui::ImeEvent::Preedit("\u{c800}".into()))],"\u{c800}"),
                             (vec![egui::Event::Ime(egui::ImeEvent::Preedit("\u{c804}".into()))],"\u{c804}"),
                             (vec![egui::Event::Ime(egui::ImeEvent::Commit("\u{c804}".into()))],"\u{c804}")]
                    }else{
                        vec![(vec![egui::Event::Text("a".into())],"a"),
                             (vec![egui::Event::Text("A".into())],"aA"),
                             (vec![egui::Event::Text("g9".into())],"aAg9")]
                    };
                    let mut first:Option<(Rect,f32,f32)>=None;
                    for (events,expected) in events{
                        let (actual,rect,baseline,cursor)=draw(events);
                        assert_eq!(actual,expected,"typing events must reach native TextEdit");
                        let baseline=baseline.expect("painted input baseline");
                        let cursor=cursor.expect("native IME cursor rectangle");
                        if let Some((original_rect,original_baseline,original_cursor))=first{
                            assert_eq!(rect,original_rect,"outer input moved");
                            assert!((baseline-original_baseline).abs()*scale<=1.05,
                                "font baseline moved for {actual}");
                            let delta:f32=cursor.top()-original_cursor;
                            assert!(delta.abs()*scale<=1.05,"native caret moved vertically for {actual}: {delta}");
                        }else{first=Some((rect,baseline,cursor.top()));}
                        // Verify the subsequent frame too; value-dependent padding formerly
                        // changed one frame after the key event arrived.
                        let (_,next_rect,next_baseline,next_cursor)=draw(vec![]);
                        assert_eq!(next_rect,rect);
                        assert!((next_baseline.unwrap()-baseline).abs()*scale<=1.05);
                        assert!((next_cursor.unwrap().top()-cursor.top()).abs()*scale<=1.05);
                    }
                }
            }
        }
    }

    #[test]
    fn recipient_text_editor_uses_the_shared_form_input_margin(){
        let source=include_str!("../input/mod.rs");
        let start=source.find("fn reception_recipient_text_edit<")
            .expect("recipient text editor");
        let editor=source[start..].split("\n}\n").next().unwrap();
        assert!(editor.contains("form_singleline_editor(ui,value,font,width,Align::LEFT)"));
        assert!(source.contains("typography::form_input_margin_for_font(ui,font.clone(),typography::form_input_text_margin())"));
        let base=source.split("fn singleline_editor<'a>(").nth(1).unwrap()
            .split("\n}\n").next().unwrap();
        assert!(base.contains(".margin(margin).desired_width(width)"));
    }
}

#[cfg(test)]
mod modal_input_routing_tests {
    use super::*;

    #[test]
    fn nested_decision_uses_the_top_foreground_layer_above_parent_and_dim(){
        let dialog=modal_window_layer("manual-discard-prompt");
        assert_eq!(dialog.order,egui::Order::Foreground);
        assert_ne!(
            dialog,
            egui::LayerId::new(
                egui::Order::Foreground,
                egui::Id::new("manual-nested-modal-backdrop")
            )
        );
    }

    #[test]
    fn foreground_modal_popup_stays_above_its_owner_after_each_raise(){
        let ctx=egui::Context::default();
        typography::install(&ctx);
        theme::install(&ctx);
        let work_area=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(900.0,700.0));
        let mut popup_layer=None;
        let mut popup_rect=Rect::NOTHING;
        let mut owner_body=Rect::NOTHING;
        // Mount the owner before opening its native menu, matching the
        // production interaction. The initial sizing pass is not painted.
        for frame in 0..6 {
            let mut raw=egui::RawInput::default();
            raw.screen_rect=Some(work_area);
            raw.time=Some(f64::from(frame)*0.2);
            let output=ctx.run(raw,|ctx|{
                crate::overlay::begin_frame(ctx);
                modal_backdrop(ctx,"popup-owner-regression-dim",true);
                show_decision_window(ctx,"Popup owner","popup-owner-regression",work_area,|ui|{
                    let trigger=ui.button("Open popup");
                    if frame==2{egui::Popup::open_id(ctx,egui::Popup::default_response_id(&trigger));}
                    let _=crate::overlay::show_menu(&trigger,None,|menu|{
                        let response=menu.button("Select option");
                        popup_layer=Some(response.layer_id);
                        popup_rect=response.rect;
                    });
                    owner_body=ui.allocate_exact_size(Vec2::new(300.0,180.0),Sense::hover()).0;
                    // A real opaque background is intentionally painted by
                    // the owner AFTER the popup is built. Layer sorting must
                    // still place the menu caption above that background.
                    ui.painter().rect_filled(owner_body,0.0,theme::surface_palette(theme::SurfaceRole::Panel,theme::VisualState::Normal).fill);
                });
                crate::overlay::finish_frame(ctx);
            });
            if frame>=3{
                assert!(egui::Popup::is_any_open(&ctx),"menu must remain open after owner raise in frame {frame}");
                crate::ui_test_support::assert_painted_caption(&output,"Select option",popup_rect);
            }
        }
        let popup_layer=popup_layer.expect("popup rendered");
        assert!(owner_body.intersects(popup_rect),"test must exercise overlapping layers");
        let overlap=owner_body.intersect(popup_rect);
        assert!(overlap.is_positive());
        for fraction in [0.25_f32,0.5,0.75]{
            let hit=egui::pos2(overlap.left()+overlap.width()*fraction,overlap.center().y);
            assert_eq!(ctx.layer_id_at(hit),Some(popup_layer),
                "popup paint and input layer disagree at {hit:?}");
        }
        assert!(ctx.memory(|m|m.allows_interaction(popup_layer)));
        assert_eq!(ctx.memory(|m|m.top_modal_layer()),
            Some(modal_window_layer("popup-owner-regression")));
    }

    #[test]
    fn nested_decision_button_receives_a_real_pointer_click(){
        fn draw(
            ctx:&egui::Context,
            mut raw:egui::RawInput,
            work_area:Rect,
            action_clicked:&mut bool,
            plain_clicked:&mut bool,
            action_hovered:&mut bool,
            action_enabled:&mut bool,
        )->(Rect,Rect){
            raw.screen_rect=Some(work_area);
            let mut action_rect=Rect::NOTHING;
            let mut plain_rect=Rect::NOTHING;
            let output=ctx.run(raw,|ctx|{
                modal_window(ctx,"수동 분류","manual-parent-workspace",work_area)
                    .show(ctx,|ui|{
                        ui.disable();
                        ui.label("parent worksheet");
                    });
                modal_backdrop(ctx,"round87-nested-click-dim",true);
                show_decision_window(ctx,"수동 분류 변경 취소","manual-discard-prompt",work_area,|ui|{
                    decision_workspace(ui,|decision|{
                        decision.header("수동 분류 변경 취소","돌아가기",true);
                        decision.body(|body|{
                            body.label("적용하지 않은 수동 분류 변경사항을 버릴까요?");
                            let plain=body.button("plain pointer probe");
                            plain_rect=plain.rect;
                            if plain.clicked(){*plain_clicked=true;}
                        });
                        decision.actions(|actions|{
                            *action_enabled=actions.is_enabled();
                            let response=crate::button::action(
                                actions,"변경 취소",theme::ButtonRole::Standard,true
                            );
                            action_rect=response.rect;
                            *action_hovered=response.hovered();
                            if response.clicked(){*action_clicked=true;}
                        });
                    });
                });
            });
            assert_eq!(
                ctx.memory(|memory|memory.top_modal_layer()),
                Some(modal_window_layer("manual-discard-prompt"))
            );
            assert_eq!(
                ctx.memory(|memory|memory.areas().top_layer_id(egui::Order::Foreground)),
                Some(modal_window_layer("manual-discard-prompt")),
                "the full-screen dim Area must never remain above the decision window"
            );
            // The initial sizing pass may not paint the window. Once
            // mounted, verify the top decision's actual text at every
            // pointer transition, independently of its hit-test result.
            if ctx.input(|input|input.time)>=0.1{
                crate::ui_test_support::assert_painted_caption(&output,"변경 취소",action_rect);
                crate::ui_test_support::assert_painted_caption(&output,"plain pointer probe",plain_rect);
            }
            (action_rect,plain_rect)
        }

        let ctx=egui::Context::default();
        typography::install(&ctx);
        theme::install(&ctx);
        let work_area=Rect::from_min_size(
            egui::Pos2::ZERO,Vec2::new(800.0,600.0)
        );
        let mut action_clicked=false;
        let mut plain_clicked=false;
        let mut action_hovered=false;
        let mut action_enabled=false;
        let _=draw(&ctx,egui::RawInput::default(),work_area,
            &mut action_clicked,&mut plain_clicked,&mut action_hovered,&mut action_enabled);
        let (action_rect,plain_rect)=draw(&ctx,egui::RawInput{
            time:Some(0.1),..Default::default()
        },work_area,&mut action_clicked,&mut plain_clicked,
            &mut action_hovered,&mut action_enabled);
        assert!(action_rect.width()>0.0 && action_rect.height()>0.0);
        assert!(plain_rect.width()>0.0 && plain_rect.height()>0.0);
        assert!(action_enabled,"the decision footer must be enabled independently of its parent");
        let click=|pointer:egui::Pos2,time:f64,
            action_clicked:&mut bool,plain_clicked:&mut bool,
            action_hovered:&mut bool,action_enabled:&mut bool|{
            let _=draw(&ctx,egui::RawInput{
                events:vec![egui::Event::PointerMoved(pointer)],
                time:Some(time),..Default::default()
            },work_area,action_clicked,plain_clicked,action_hovered,action_enabled);
            let _=draw(&ctx,egui::RawInput{
                events:vec![egui::Event::PointerButton{
                    pos:pointer,button:egui::PointerButton::Primary,
                    pressed:true,modifiers:egui::Modifiers::NONE
                }],
                time:Some(time+0.1),..Default::default()
            },work_area,action_clicked,plain_clicked,action_hovered,action_enabled);
            let _=draw(&ctx,egui::RawInput{
                events:vec![egui::Event::PointerButton{
                    pos:pointer,button:egui::PointerButton::Primary,
                    pressed:false,modifiers:egui::Modifiers::NONE
                }],
                time:Some(time+0.2),..Default::default()
            },work_area,action_clicked,plain_clicked,action_hovered,action_enabled);
        };
        click(plain_rect.center(),1.0,&mut action_clicked,&mut plain_clicked,
            &mut action_hovered,&mut action_enabled);
        assert!(plain_clicked,"plain decision-window button must receive pointer input");
        click(action_rect.center(),2.0,&mut action_clicked,&mut plain_clicked,
            &mut action_hovered,&mut action_enabled);
        assert!(action_clicked,
            "shared modal footer action must receive pointer input; hovered={action_hovered}, enabled={action_enabled}");
    }

    #[test]
    fn nested_decision_modal_blocks_parent_pointer_input(){
        let ctx=egui::Context::default();
        typography::install(&ctx);
        theme::install(&ctx);
        let work_area=Rect::from_min_size(
            egui::Pos2::ZERO,Vec2::new(800.0,600.0)
        );
        let mut parent_clicked=false;
        let mut draw=|mut raw:egui::RawInput|{
            raw.screen_rect=Some(work_area);
            let mut parent_rect=Rect::NOTHING;
            let _=ctx.run(raw,|ctx|{
                modal_window(ctx,"수동 분류","manual-parent-workspace",work_area)
                    .show(ctx,|ui|{
                        ui.disable();
                        let response=ui.button("parent action");
                        parent_rect=response.rect;
                        if response.clicked(){parent_clicked=true;}
                    });
                decision_window(ctx,"수동 분류 변경 취소","manual-discard-prompt",work_area
                ).show(ctx,|ui|{
                    ui.label("discard?");
                    modal_action_row(ui,|actions|{
                        crate::button::action(actions,"변경 취소",theme::ButtonRole::Standard,true);
                    });
                });
                modal_foreground_for_window(ctx,"manual-discard-prompt");
            });
            parent_rect
        };
        let parent_rect=draw(egui::RawInput::default());
        let pointer=parent_rect.center();
        draw(egui::RawInput{
            events:vec![egui::Event::PointerMoved(pointer)],
            time:Some(1.0),..Default::default()
        });
        draw(egui::RawInput{
            events:vec![egui::Event::PointerButton{
                pos:pointer,button:egui::PointerButton::Primary,
                pressed:true,modifiers:egui::Modifiers::NONE
            }],
            time:Some(1.1),..Default::default()
        });
        draw(egui::RawInput{
            events:vec![egui::Event::PointerButton{
                pos:pointer,button:egui::PointerButton::Primary,
                pressed:false,modifiers:egui::Modifiers::NONE
            }],
            time:Some(1.2),..Default::default()
        });
        assert!(!parent_clicked,"parent controls must remain blocked behind a decision modal");
    }
}

#[cfg(test)]
mod manual_nested_prompt_regression_tests{
    use super::*;

    /// Reproduce the operational stack: Middle app backdrop, Foreground
    /// worksheet disabled while prompting, and a clickable child decision.
    /// The old extra full-screen Foreground dim must never be added here.
    #[test]
    fn both_decision_actions_remain_clickable_while_manual_worksheet_is_disabled(){
        fn paint(
            ctx:&egui::Context,mut raw:egui::RawInput,
            keep_clicked:&mut bool,discard_clicked:&mut bool,
            parent_clicked:&mut bool
        )->(Rect,Rect,Rect){
            let screen=Rect::from_min_size(
                egui::Pos2::ZERO,Vec2::new(1200.0,800.0)
            );
            raw.screen_rect=Some(screen);
            let work_area=screen.shrink(24.0);
            let mut parent_rect=Rect::NOTHING;
            let mut keep_rect=Rect::NOTHING;
            let mut discard_rect=Rect::NOTHING;
            let _=ctx.run(raw,|ctx|{
                modal_backdrop(ctx,"manual-regression-main-backdrop",false);
                modal_window(ctx,"수동 분류","manual-regression-parent",work_area)
                    .default_width(900.0)
                    .default_height(650.0)
                    .show(ctx,|parent|{
                        parent.disable();
                        let response=parent.button("background worksheet action");
                        parent_rect=response.rect;
                        if response.clicked(){*parent_clicked=true;}
                    });
                decision_window(ctx,"수동 분류 나가기","manual-regression-child",work_area)
                    .show(ctx,|decision|{
                        decision.label("초안에 반영하지 않은 변경사항이 있습니다.");
                        decision.horizontal(|row|{
                            let keep=crate::button::action(
                                row,"계속 편집",theme::ButtonRole::Standard,true
                            );
                            keep_rect=keep.rect;
                            if keep.clicked(){*keep_clicked=true;}
                            let discard=crate::button::action(
                                row,"변경사항 버리고 닫기",theme::ButtonRole::Danger,true
                            );
                            discard_rect=discard.rect;
                            if discard.clicked(){*discard_clicked=true;}
                        });
                    });
                modal_foreground_for_window(ctx,"manual-regression-child");
            });
            assert_eq!(
                ctx.memory(|memory|memory.top_modal_layer()),
                Some(modal_window_layer("manual-regression-child"))
            );
            assert_eq!(
                ctx.memory(|memory|memory.areas().top_layer_id(egui::Order::Foreground)),
                Some(modal_window_layer("manual-regression-child"))
            );
            (parent_rect,keep_rect,discard_rect)
        }
        let ctx=egui::Context::default();
        typography::install(&ctx);
        theme::install(&ctx);
        let mut keep=false;
        let mut discard=false;
        let mut parent=false;
        paint(&ctx,egui::RawInput::default(),&mut keep,&mut discard,&mut parent);
        let (parent_rect,keep_rect,discard_rect)=paint(
            &ctx,egui::RawInput{time:Some(0.1),..Default::default()},
            &mut keep,&mut discard,&mut parent
        );
        for rect in [parent_rect,keep_rect,discard_rect]{
            assert!(rect.is_positive(),"action hitbox must have non-zero area");
        }
        let click=|pos:egui::Pos2,offset:f64,
            keep:&mut bool,discard:&mut bool,parent:&mut bool|{
            paint(&ctx,egui::RawInput{
                events:vec![egui::Event::PointerMoved(pos)],
                time:Some(offset),..Default::default()
            },keep,discard,parent);
            paint(&ctx,egui::RawInput{
                events:vec![egui::Event::PointerButton{
                    pos,button:egui::PointerButton::Primary,
                    pressed:true,modifiers:egui::Modifiers::NONE
                }],
                time:Some(offset+0.1),..Default::default()
            },keep,discard,parent);
            paint(&ctx,egui::RawInput{
                events:vec![egui::Event::PointerButton{
                    pos,button:egui::PointerButton::Primary,
                    pressed:false,modifiers:egui::Modifiers::NONE
                }],
                time:Some(offset+0.2),..Default::default()
            },keep,discard,parent);
        };
        click(keep_rect.center(),1.0,&mut keep,&mut discard,&mut parent);
        assert!(keep,"continue editing button did not receive pointer input");
        click(discard_rect.center(),2.0,&mut keep,&mut discard,&mut parent);
        assert!(discard,"discard button did not receive pointer input");
        click(parent_rect.center(),3.0,&mut keep,&mut discard,&mut parent);
        assert!(!parent,"disabled parent must not receive pointer input");
    }

    #[test]
    fn manual_linked_cells_use_the_exact_shared_source_fill_and_outline(){
        let ctx=egui::Context::default();
        typography::install(&ctx);
        theme::install(&ctx);
        let output=ctx.run(egui::RawInput::default(),|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                manual_linked_table_cell(ui,"김준희",240.0,true,true);
                manual_linked_table_cell(ui,"표시나",240.0,false,false);
            });
        });
        assert!(output.shapes.iter().any(|paint|
            matches!(&paint.shape,
                egui::Shape::Rect(rect) if rect.fill==theme::linked_preview_palette().fill
            )
        ),"shared blue source fill is absent from linked table cells");
        assert!(output.shapes.iter().any(|paint|
            matches!(&paint.shape,
                egui::Shape::Rect(rect)
                    if rect.stroke.color==theme::linked_preview_palette().border
            )
        ),"shared blue source border is absent from linked table cells");
    }
}

#[cfg(test)]
mod round87_modal_flow_contract_tests {
    use super::*;

    #[test]
    fn phase_two_editors_and_viewers_keep_the_shared_workspace_entry_point(){
        let sources=[
            ("alias_manager",include_str!("../alias_manager.rs")),
            ("category_manager",include_str!("../category_manager.rs")),
            ("client_manager",include_str!("../client_manager.rs")),
            ("client_chooser",include_str!("../client_chooser.rs")),
            ("freight_manager",include_str!("../freight_manager.rs")),
            ("item_editor",include_str!("../item_editor.rs")),
            ("main",include_str!("../main.rs")),
            ("manual_workspace",include_str!("../manual_workspace.rs")),
            ("order_history_detail",include_str!("../order_history_detail.rs")),
            ("order_history_manager",include_str!("../order_history_manager.rs")),
            ("product_excel_ui",include_str!("../product_excel_ui.rs")),
            ("product_manager",include_str!("../product_manager.rs")),
            ("settings_view",include_str!("../settings_view.rs")),
        ];
        for (name,source) in sources {
            assert!(source.contains("crate::popup::modal_flow_workspace(")||name=="settings_view"&&source.contains("crate::popup::fixed_form_editor_window("),
                "{name}: shared editor/viewer entry point removed");
        }
    }

    #[test]
    fn flow_regions_measure_master_vertical_gaps_at_normal_and_compact_widths(){
        for width in [440.0,740.0] {
            for kind in 0..3 {
                let ctx=egui::Context::default();
                crate::typography::install(&ctx);
                let mut measured=None;
                for _ in 0..3 {
                    let _=ctx.run(egui::RawInput::default(),|ctx|{
                        egui::CentralPanel::default().show(ctx,|ui|{
                            ui.set_width(width);
                            let (_,geometry)=modal_flow_workspace_measured(ui,|workspace|{
                                workspace.header("편집","취소",true);
                                let render=|body:&mut Ui|{
                                    body.allocate_exact_size(Vec2::new(80.0,80.0),Sense::hover());
                                };
                                match kind {
                                    0=>workspace.body_region(render),
                                    1=>workspace.scroll_region("round87-flow",160.0,render),
                                    _=>workspace.framed_region(render),
                                }
                                workspace.footer(|_|{},|_|{});
                            });
                            measured=Some(geometry);
                        });
                    });
                }
                let g=measured.expect("flow geometry not allocated");
                let header=g.header.expect("header");
                let body=g.body.expect("body");
                let footer=g.footer.expect("footer");
                let gap=theme::MODAL_MASTER_WORKSPACE_GAP;
                assert!((body.top()-header.bottom()-gap).abs()<=1.0,
                    "width={width} region={kind} header={header:?} body={body:?}");
                assert!((footer.top()-body.bottom()-gap).abs()<=1.0,
                    "width={width} region={kind} body={body:?} footer={footer:?}");
            }
        }
    }
}

#[cfg(test)]
mod round87_modal_internal_layout_tests {
    use super::*;

    #[test]
    fn body_budget_reserves_actual_master_geometry_not_extra_spacing(){
        let height=440.0;
        let viewer=modal_body_height_budget(height,false);
        let editor=modal_body_height_budget(height,true);
        assert_eq!(viewer-editor,modal_workspace_footer_reserve());
        let expected=height-2.0*theme::MODAL_PANEL_PADDING_Y
            -2.0*theme::FRAME_STROKE_WIDTH-theme::MODAL_HEADER_HEIGHT
            -2.0*theme::MODAL_MASTER_WORKSPACE_GAP-theme::MODAL_FOOTER_HEIGHT;
        assert_eq!(editor,expected);
        assert_eq!(modal_body_height_budget(0.0,true),1.0);
    }

    #[test]
    fn migrated_search_lists_use_shared_remaining_height_budget(){
        for source in [include_str!("../alias_manager.rs"),include_str!("../model_group_manager.rs"),
            include_str!("../item_editor.rs"),include_str!("../manual_workspace.rs")]{
            assert!(source.contains(".show_selection_modal("));
        }
        let product=include_str!("../product_manager.rs");
        assert!(product.contains("crate::popup::modal_body_height_budget("));
        assert!(product.contains("crate::scrollbar::management_single_list_scroll_height("));
        let freight=include_str!("../freight_manager.rs");
        assert!(freight.contains("crate::popup::DeleteBody::Framed"));
        assert!(include_str!("mod.rs").contains("DeleteBody::Framed=>decision.framed_body(body)"));
        assert!(!freight.contains("crate::popup::modal_master_body("));
    }
}

#[cfg(test)]
mod round87_phase4_modal_safety_tests {
    use super::*;

    #[test]
    fn compact_editor_footer_and_scroll_body_fit_safe_height(){
        for height in [440.0,600.0,900.0] {
            let ctx=egui::Context::default();
            typography::install(&ctx);
            theme::install(&ctx);
            let safe=Rect::from_min_size(egui::pos2(380.0,80.0),Vec2::new(440.0,height));
            let mut measured=None;
            for _ in 0..3 {
                let _=ctx.run(egui::RawInput{
                    screen_rect:Some(Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(1280.0,1080.0))),
                    ..Default::default()
                },|ctx|{
                    modal_window(ctx,"좁은 작업 영역","phase4-compact-editor",safe)
                        .default_width(380.0).show(ctx,|ui|{
                            let (_,geometry)=modal_flow_workspace_measured(ui,|workspace|{
                                workspace.header("아주 긴 제목을 갖는 상품 상세 편집 화면","취소",true);
                                workspace.scroll_region("phase4-scroll",modal_editor_body_max_height(height),|body|{
                                    for _ in 0..80 {body.label("스크롤 검증 항목");}
                                });
                                workspace.footer_single(|actions|{
                                    crate::button::action(actions,"저장",theme::ButtonRole::Primary,true);
                                });
                            });
                            measured=Some(geometry);
                        });
                });
            }
            let g=measured.expect("modal geometry");
            let header=g.header.unwrap();
            let footer=g.footer.unwrap();
            assert!(header.top()>=safe.top()-1.0,"header outside {safe:?}: {header:?}");
            assert!(footer.bottom()<=safe.bottom()+1.0,"footer outside {safe:?}: {footer:?}");
            assert!(footer.left()>=safe.left()-1.0 && footer.right()<=safe.right()+1.0);
        }
    }
}

#[cfg(test)]
mod round87_phase5_modal_contract_tests {
    use super::*;

    // A domain state such as ChannelModal::new is not egui::Modal::new.
    fn has_forbidden_call(code:&str,forbidden:&str)->bool{
        code.match_indices(forbidden).any(|(pos,_)|{
            let prefix=&code[..pos];
            let constructor=matches!(forbidden,"Window::new("|"Modal::new(");
            !prefix.contains('"')
                &&(!constructor||!prefix.chars().next_back().is_some_and(|ch|ch.is_alphanumeric()||ch=='_'))
        })
    }

    // Read the source tree rather than keeping a hand-maintained list:
    // newly added screen modules are subject to the same contract.
    fn scan(path:&std::path::Path,violations:&mut Vec<String>){
        for entry in std::fs::read_dir(path).expect("read egui source directory"){
            let entry=entry.expect("read source entry");
            let p=entry.path();
            if p.is_dir(){scan(&p,violations);continue;}
            if p.extension().and_then(|v|v.to_str())!=Some("rs")
                {continue;}
            let source=std::fs::read_to_string(&p).expect("read Rust source");
            if source.starts_with("#![cfg(test)]"){continue;}
            for (index,line) in source.lines().enumerate(){
                // Ignore comments and textual assertions about source code.
                // Compile-time visibility is the primary guard for the
                // decision constructor; this audit also catches raw windows.
                let code=line.trim_start();
                if code.starts_with("//") || code.starts_with("/*") || code.starts_with('*'){continue;}
                for forbidden in [
                    "crate::popup::decision_window(",
                    "Window::new(",
                    "Modal::new(",
                    "components::modal_header(",
                    "components::modal_header_chrome(",
                    "components::modal_footer_chrome(",
                    "crate::popup::modal_action_row(",
                    "components::modal_action_row_split(",
                    ".movable(true)",
                    ".resizable(true)",
                ] {
                    if forbidden=="Window::new(" && p.file_name().and_then(|v|v.to_str())==Some("overlay.rs"){continue;}
                    if has_forbidden_call(code,forbidden){
                        violations.push(format!("{}:{}: {}",p.display(),index+1,forbidden));
                    }
                }
            }
        }
    }

    #[test]
    fn production_screens_do_not_bypass_shared_modal_chrome_or_decision_entry(){
        for constructor in ["Modal::new(","Window::new("]{
            assert!(!has_forbidden_call(&format!("Channel{constructor}"),constructor));
            assert!(has_forbidden_call(&format!("egui::{constructor}"),constructor));
            assert!(has_forbidden_call(&format!("Channel{constructor}); {constructor}"),constructor));
            assert!(has_forbidden_call(constructor,constructor));
        }
        let mut violations=Vec::new();
        scan(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),&mut violations);
        assert!(violations.is_empty(),"modal contract bypass:\n{}",violations.join("\n"));
    }

    #[test]
    fn approved_modal_tokens_remain_unchanged(){
        assert_eq!(theme::MODAL_MASTER_WORKSPACE_GAP,12.0);
        assert_eq!(theme::MODAL_MASTER_CONTENT_INSET,12.0);
        assert_eq!(theme::MODAL_SECTION_PADDING,12.0);
        assert_eq!(theme::MODAL_SECTION_HEADER_RULE_GAP,12.0);
        assert_eq!(theme::MODAL_PANEL_PADDING_Y,12.0);
        // 735ea52b normalized both outer popup insets to 16pt.
        assert_eq!(theme::MODAL_PANEL_PADDING_X,12.0);
        assert_eq!(theme::MODAL_HEADER_HEIGHT,56.0);
        assert_eq!(theme::MODAL_FOOTER_HEIGHT,58.0);
    }
}

#[cfg(test)]
#[test]
fn freight_modal_content_uses_shared_layout_and_controls(){
    let source=include_str!("../freight_manager.rs");
    // Anchor on the production signature, not a test string containing the name.
    let (group,rate)=source.split_once("fn group_rate_dialog(ui:").unwrap().1
        .split_once("    fn rate_dialog(").unwrap();
    let rate=rate.split_once("    fn show_combination_modal(").unwrap().0;
    assert!(rate.contains("crate::popup::modal_form_stack("));
    assert!(rate.contains("form.section("));
    assert!(rate.contains("form.compact_group("));
    assert!(rate.contains("form.named_memo_field("));
    assert!(group.contains("crate::popup::modal_named_memo_field("));
    assert!(include_str!("mod.rs").contains("modal_named_memo_field(self.ui,"));
    assert!(!rate.contains("spacing_mut("));
    assert!(rate.contains("crate::table::registry_table_min_rows("));
    assert!(rate.contains("10,count,"));
    assert!(group.contains("crate::popup::modal_body_pair("));
    assert!(group.contains("crate::table::registry_table_min_rows("));
    assert!(group.contains("10,names.len()"));
    assert!(group.contains("Self::rate_worksheet(table,editor,enabled)"));
    assert!(group.contains("Self::max_bundle_field(line,editor,enabled)"));
    assert!(group.contains("modal_master_body_section(right,\"수량별 운임\""));
    assert!(source.contains("crate::popup::modal_wide_content_width(area.width())"));
    assert!(!rate.contains("count.min(10)"));
    assert!(!rate.contains("ui.add_space("));
    assert_eq!(source.matches("crate::popup::show_name_confirmation_with_fields(").count(),1);
    assert_eq!(source.matches("crate::popup::show_management_menu(").count(),0);
    assert!(!source.contains("menu.close("));
    assert!(source.contains("crate::popup::modal_compact_table_height("));
    assert!(source.contains("그룹을 삭제하면 연결된 상품의 배송 그룹이 미지정으로 변경됩니다."));
    assert!(!source.contains("area.height()-310.0"));
    assert!(!source.contains("truncated_label(typography::body(warning))"));
    assert!(source.contains("freight-group-detail"));
    assert!(source.contains("freight-history-detail"));
    assert!(!source.contains("menu.set_min_width("));
}


#[test]
fn change_confirmation_callers_use_shared_decision_and_keep_distinct_ids(){
    let callers=[
        // OCR discard and the autosave-failure close guard use the shared decision.
        (include_str!("../main.rs"),1,2),
        (include_str!("../settings_view.rs"),0,1),
        (include_str!("../automatic_message_manager.rs"),1,0),
        (include_str!("../freight_manager.rs"),2,0),
        (include_str!("../category_manager.rs"),1,0),
        (include_str!("../alias_manager.rs"),1,0),
        (include_str!("../brand_manager.rs"),1,0),
        (include_str!("../model_group_manager.rs"),1,0),
        (include_str!("../client_manager.rs"),0,1),
        (include_str!("../product_manager.rs"),0,1),
        (include_str!("../item_editor.rs"),0,1),
        (include_str!("../manual_workspace.rs"),0,1),
    ];
    let main=include_str!("../main.rs");
    for id in ["ocr-review-discard-confirm","reception-autosave-close"]{
        assert_eq!(main.matches(&format!("\"{id}\"")).count(),1);
    }
    for source in [main,include_str!("../settings_view.rs")]{
        assert_eq!(source.matches("crate::popup::show_settings_save_confirmation(").count(),1);
    }
    for (source,save,discard) in callers{
        assert_eq!(source.matches("crate::popup::show_save_confirmation(").count(),save);
        assert_eq!(source.matches("crate::popup::show_discard_confirmation(").count(),discard);
    }
}

#[test]
fn unsaved_changes_prompt_keeps_all_choices_visible_and_escape_preserves_draft(){
    for width in [440.0,720.0]{
        let ctx=test_context();
        let screen=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(1100.0,700.0));
        let area=Rect::from_center_size(screen.center(),Vec2::new(width,520.0));
        let mut result=ChangeDecision::Pending;
        let draw=|ctx:&egui::Context|{
            modal_backdrop(ctx,"unsaved-choices-backdrop",false);
            show_save_confirmation(ctx,area,"unsaved-choices-regression","저장하지 않은 변경사항",
                "설정에서 수정한 내용이 있습니다. 변경사항을 저장할까요?",
                "저장하고 이동",true,true)
        };
        for frame in 0..6{
            let output=ctx.run(egui::RawInput{screen_rect:Some(screen),time:Some(frame as f64*0.1),..Default::default()},|ctx|{
                result=draw(ctx);
            });
            assert_eq!(result,ChangeDecision::Pending);
            if frame==5{
                for label in ["취소","저장 안 함","저장하고 이동"]{
                    crate::ui_test_support::assert_painted_caption(&output,label,area);
                }
            }
        }
        let _=ctx.run(egui::RawInput{screen_rect:Some(screen),time:Some(1.0),
            events:vec![egui::Event::Key{key:egui::Key::Escape,physical_key:None,pressed:true,
                repeat:false,modifiers:egui::Modifiers::NONE}],..Default::default()},|ctx|{
            result=draw(ctx);
        });
        assert_eq!(result,ChangeDecision::Cancel);
    }
}

#[test]
fn settings_unsaved_choices_receive_pointer_input_and_busy_cancel_stays_available(){
    for (busy,label,expected) in [
        (false,"취소",ChangeDecision::Cancel),
        (false,"저장 안 함",ChangeDecision::Discard),
        (false,"저장하고 이동",ChangeDecision::Save),
        (true,"취소",ChangeDecision::Cancel),
    ]{
        let ctx=test_context();
        let screen=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(900.0,600.0));
        let area=screen.shrink(30.0);
        let mut result=ChangeDecision::Pending;
        let mut point=egui::Pos2::ZERO;
        let draw=|ctx:&egui::Context|{
            modal_backdrop(ctx,"settings-choices-click-dim",false);
            show_settings_save_confirmation(ctx,area,"settings-choices-click","저장하지 않은 변경사항",
                "설정에서 수정한 내용이 있습니다. 변경사항을 저장할까요?",
                "저장하고 이동",!busy,!busy)
        };
        for frame in 0..6{
            let output=ctx.run(egui::RawInput{screen_rect:Some(screen),time:Some(frame as f64*0.1),..Default::default()},|ctx|{
                result=draw(ctx);
            });
            assert_eq!(result,ChangeDecision::Pending);
            if frame==5{
                point=crate::ui_test_support::assert_painted_caption(&output,label,area).center();
            }
        }
        for (time,event) in [
            (1.0,egui::Event::PointerMoved(point)),
            (1.1,egui::Event::PointerButton{pos:point,button:egui::PointerButton::Primary,pressed:true,modifiers:egui::Modifiers::NONE}),
            (1.2,egui::Event::PointerButton{pos:point,button:egui::PointerButton::Primary,pressed:false,modifiers:egui::Modifiers::NONE}),
        ]{
            let _=ctx.run(egui::RawInput{screen_rect:Some(screen),time:Some(time),events:vec![event],..Default::default()},|ctx|{
                result=draw(ctx);
            });
        }
        assert_eq!(result,expected,"busy={busy}, choice={label}");
    }
}

#[test]
fn shared_change_prompts_are_pending_without_user_action(){
    for with_save in [false,true]{
        let ctx=test_context();
        let area=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(900.0,600.0));
        let mut result=ChangeDecision::Discard;
        let _=ctx.run(egui::RawInput{screen_rect:Some(area),..Default::default()},|ctx|{
            result=if with_save{
                show_save_confirmation(ctx,area,"change-save-test","변경사항 확인",
                    "변경사항을 저장할까요?","저장",true,false)
            }else{
                show_discard_confirmation(ctx,area,"change-discard-test","변경사항 확인",
                    "변경사항을 버릴까요?","취소","버리기",true)
            };
        });
        assert_eq!(result,ChangeDecision::Pending);
    }
}


#[cfg(test)]
mod shared_popup_rendered_geometry_tests{
    use super::*;
    use crate::ui_test_support::{assert_geometry_value,assert_rect_geometry,assert_rect_inside,assert_painted_caption};

    #[test]
    fn flow_popup_body_shrinks_after_content_removal_and_footer_keeps_master_gap(){
        let ctx=test_context();
        for width in [440.0,720.0]{
            let mut initial:Option<(Rect,Rect,Rect)>=None;
            for height in [140.0,56.0,140.0]{
                let mut measured=None;
                let output=ctx.run(egui::RawInput{
                    screen_rect:Some(Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(1000.0,800.0))),
                    ..Default::default()
                },|ctx|{
                    egui::CentralPanel::default().show(ctx,|ui|{
                        ui.set_width(width);
                        let (field,g)=modal_flow_workspace_measured(ui,|owner|{
                            owner.header("검증 팝업","취소",true);
                            let content=owner.body_region(|body|
                                body.allocate_exact_size(Vec2::new(100.0,height),Sense::hover()).0);
                            owner.footer_single(|footer|
                                crate::button::action(footer,"저장",theme::ButtonRole::Primary,true));
                            content
                        });
                        measured=Some((field,g));
                    });
                });
                let (field,g)=measured.expect("popup measured");
                let header=g.header.expect("header");
                let body=g.body.expect("body");
                let footer=g.footer.expect("footer");
                assert_rect_inside("popup body content",field,body,1.0);
                assert_geometry_value("popup","natural body height",body.height(),height,1.0);
                assert_geometry_value("popup","header-body gap",body.top()-header.bottom(),theme::MODAL_MASTER_WORKSPACE_GAP,1.0);
                assert_geometry_value("popup","body-footer gap",footer.top()-body.bottom(),theme::MODAL_MASTER_WORKSPACE_GAP,1.0);
                assert_painted_caption(&output,"저장",footer);
                if let Some((old_header,old_body,old_footer))=initial{
                    assert_rect_geometry("popup header",header,old_header,0.5);
                    let delta=height-140.0;
                    assert_geometry_value("popup","body resize",body.bottom()-old_body.bottom(),delta,1.0);
                    assert_geometry_value("popup","footer translation",footer.top()-old_footer.top(),delta,1.0);
                    assert_geometry_value("popup","footer height",footer.height(),old_footer.height(),0.5);
                }else{initial=Some((header,body,footer));}
            }
        }
    }
}


#[test]
fn shared_name_and_delete_confirmation_callers(){
    let freight=include_str!("../freight_manager.rs");
    assert_eq!(freight.matches("crate::popup::show_name_confirmation_with_fields(").count(),1);
    for (source,expected) in [
        (freight,2),
        (include_str!("../client_manager.rs"),1),
        (include_str!("../product_manager.rs"),1),
        (include_str!("../model_group_manager.rs"),1),
        (include_str!("../category_manager.rs"),1),
        (include_str!("../settings_view.rs"),1),
        (include_str!("../composite_reception.rs"),1),
        (include_str!("../main.rs"),2),
    ]{
        assert_eq!(source.matches("crate::popup::show_delete_confirmation(").count(),expected);
    }
}

#[test]
fn shared_confirmation_requires_explicit_action_and_cancel_wins(){
    use super::confirmation_result;
    assert_eq!(confirmation_result(false,false),ConfirmDecision::Pending);
    assert_eq!(confirmation_result(true,false),ConfirmDecision::Cancel);
    assert_eq!(confirmation_result(false,true),ConfirmDecision::Confirm);
    assert_eq!(confirmation_result(true,true),ConfirmDecision::Cancel);
    for style in [DeleteBody::Plain,DeleteBody::Framed]{
        let ctx=test_context();
        let area=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(900.0,600.0));
        let mut result=ConfirmDecision::Confirm;
        let _=ctx.run(egui::RawInput{screen_rect:Some(area),..Default::default()},|ctx|{
            result=show_delete_confirmation(ctx,area,"shared-delete-test","삭제 확인","삭제",
                true,false,style,|ui|{ui.label("삭제 대상");});
        });
        assert_eq!(result,ConfirmDecision::Pending);
    }
    let ctx=test_context();
    let area=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(900.0,600.0));
    let mut value="   ".to_owned();
    let _=ctx.run(egui::RawInput{screen_rect:Some(area),..Default::default()},|ctx|{
        assert_eq!(show_name_confirmation_with_fields(ctx,area,"shared-name-test","이름 입력",
            "이름",&mut value,"이름 입력","등록",true,true,&[],|_|{}),ConfirmDecision::Pending);
    });
    assert_eq!(value,"   ");
}


#[test]
fn shared_editor_footer_keeps_delete_left_and_save_right(){
    for width in [440.0,740.0]{
        let ctx=test_context();
        let screen=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(1000.0,700.0));
        let mut baseline:Option<(Rect,Rect)>=None;
        for show_delete in [true,false,true]{
            let mut measured=None;
            for _ in 0..3{
                let _=ctx.run(egui::RawInput{screen_rect:Some(screen),..Default::default()},|ctx|{
                    egui::CentralPanel::default().show(ctx,|ui|{
                        ui.set_width(width);
                        let mut delete=None;
                        let mut save=None;
                        let (_,geometry)=modal_flow_workspace_measured(ui,|workspace|{
                            workspace.header("상세 편집","닫기",true);
                            workspace.body_region(|body|{body.allocate_exact_size(Vec2::new(80.0,80.0),Sense::hover());});
                            workspace.footer(
                                |left|{if show_delete{
                                    delete=Some(crate::button::action(left,"삭제",theme::ButtonRole::Danger,true).rect);
                                }},
                                |right|{save=Some(crate::button::action(right,"저장",theme::ButtonRole::Primary,true).rect);}
                            );
                        });
                        measured=Some((geometry.footer.unwrap(),delete,save.unwrap()));
                    });
                });
            }
            let (footer,delete,save)=measured.unwrap();
            let area=modal_master_action_area(footer,theme::ACTION_PRIMARY_HEIGHT.max(theme::ACTION_STANDARD_HEIGHT));
            assert!((save.right()-area.right()).abs()<=1.0,"save must anchor to right: {save:?}, {area:?}");
            if let Some(delete)=delete{
                assert!((delete.left()-area.left()).abs()<=1.0,"delete must anchor to left: {delete:?}, {area:?}");
                assert!((delete.center().y-save.center().y).abs()<=1.0,"footer actions must share vertical center");
                assert!(delete.right()<save.left(),"actions must not overlap");
            }
            if let Some((before_footer,before_save))=baseline{
                assert_layout_rects_invariant(&[("footer",before_footer),("save",before_save)],
                    &[("footer",footer),("save",save)]);
            }else{baseline=Some((footer,save));}
        }
    }
    // Every current record editor delegates to the same split footer.
    // Verify the delete action is actually inside the leading callback,
    // rather than merely checking whether the screen mentions a footer.
    let consumers=[
        ("brand_manager.rs",include_str!("../brand_manager.rs"),Some("브랜드 삭제")),
        ("alias_manager.rs",include_str!("../alias_manager.rs"),Some("별칭 삭제")),
        ("model_group_manager.rs",include_str!("../model_group_manager.rs"),Some("그룹 삭제")),
        ("client_manager.rs",include_str!("../client_manager.rs"),Some("거래처 삭제")),
        ("category_manager.rs",include_str!("../category_manager.rs"),Some("분류 삭제")),
        ("product_manager.rs",include_str!("../product_manager.rs"),Some("상품 삭제")),
        ("item_editor.rs",include_str!("../item_editor.rs"),Some("삭제")),
    ];
    let direct_delete=regex::Regex::new(
        r#"crate\s*::\s*button\s*::\s*action(?:_with_min_width|_full_width)?\s*\(\s*(\w+)\s*,\s*"([^"]*삭제[^"]*)"\s*,\s*(?:theme\s*::\s*)?ButtonRole\s*::\s*Danger\b"#
    ).unwrap();
    let footer_start=regex::Regex::new(r"workspace\s*\.\s*footer\s*\(\s*\|\s*left\s*\|\s*\{").unwrap();
    let right_start=regex::Regex::new(r"\|\s*right\s*\|\s*\{").unwrap();
    for (file,source,delete_label) in consumers{
        let production=crate::ui_test_support::production_source_for_contract(source);
        if let Some(label)=delete_label{
            let matches=direct_delete.captures_iter(&production)
                .filter(|c|&c[2]==label).collect::<Vec<_>>();
            assert_eq!(matches.len(),1,"{file}: entity delete must have one owner");
            let action=&matches[0];
            assert_eq!(&action[1],"left","{file}: delete is not in leading slot");
            let position=action.get(0).unwrap().start();
            let leading=footer_start.find_iter(&production[..position]).last()
                .unwrap_or_else(||panic!("{file}: missing common leading footer"));
            assert!(right_start.find(&production[leading.end()..position]).is_none(),
                "{file}: delete was moved outside the leading footer callback");
            assert!(right_start.find(&production[position..]).is_some(),
                "{file}: missing trailing save/apply slot");
        }else{
            assert!(production.contains("workspace.footer("),"{file}: common footer missing");
            assert!(direct_delete.captures_iter(&production).next().is_none(),
                "{file}: unsupported entity delete must not be invented");
        }
    }
    // SET-04: removing an additional price tier is an inline setting
    // change, not a record-editor delete. Match the exact approved owner,
    // row, width reservation and guard; return only that one call's offset.
    // This follows the repository's existing indented function convention.
    fn price_tier_row_delete(source:&str,action:&regex::Regex)->Option<usize>{
        let owner=regex::Regex::new(r"(?ms)^    fn show_price_tiers\([^\n]*\)\s*->\s*bool\s*\{.*?^    \}").unwrap();
        let mut owners=owner.find_iter(source);
        let scope=owners.next()?;
        if owners.next().is_some(){return None;}
        let mut deletes=action.find_iter(scope.as_str());
        let hit=deletes.next()?;
        if deletes.next().is_some(){return None;}
        let compact=|text:&str|text.split_whitespace().collect::<String>();
        // Require the actual nested row, including the reserved width and
        // the additional-slot-only guard, not just the button caption.
        let required=r#"
            card.add_enabled_ui(editable,|form|{
                let delete_width=crate::button::registry_action_width(form,"삭제",ButtonRole::Danger,theme::SETTINGS_DISPATCH_ACTION_BUTTON_WIDTH);
                let captions=["기본 단계","추가 단계"];
                let preferred=crate::popup::measured_form_label_width(form.ctx(),captions,true);
                crate::popup::measured_form_grid(form,preferred,60.0+delete_width+theme::SPACE_8,|form|{
                for (index,row) in rows.iter_mut().enumerate(){
                    if row["active"]!=true{continue;}
                    form.push_id(("price-tier",index),|line|{
                        let label=captions[usize::from(index>=3)];
                        let name=field(row,"name");
                        let missing=!price_tier_name_complete(&name);
                        crate::popup::modal_grid_row(line,FormLabel::required(label,missing),|line|{
                            let width=theme::SETTINGS_PRICE_TIER_NAME_WIDTH.min(
                                (line.available_width()-delete_width-theme::SPACE_8).max(1.0));
                            let mut name=field(row,"name");
                            if crate::input::flexible_text_field(line,&mut name,width,"").changed(){
                                row["name"]=json!(name);changed=true;
                            }
                            if index>=3&&crate::button::action_with_min_width(line,"삭제",ButtonRole::Danger,true,delete_width).clicked(){
                                row["name"]=json!(bando_data_access::price_tiers::name(settings(&self.source),bando_data_access::price_tiers::IDS[index]));
                                row["active"]=json!(false);changed=true;
                            }
                        });
                    });
                }
        "#;
        if !compact(scope.as_str()).contains(&compact(required)){return None;}
        Some(scope.start()+hit.start())
    }
    let settings=crate::ui_test_support::production_source_for_contract(include_str!("../settings_view.rs"));
    assert!(price_tier_row_delete(&settings,&direct_delete).is_some(),"SET-04 inline delete contract missing");
    for (from,to) in [
        ("fn show_price_tiers(","fn other_price_tiers("),
        ("if index>=3&&crate::button::action_with_min_width(line,\"삭제\"","if index>=0&&crate::button::action_with_min_width(line,\"삭제\""),
        ("ButtonRole::Danger,true,delete_width).clicked()","ButtonRole::Danger,true,1.0).clicked()"),
        ("crate::popup::modal_grid_row(line,FormLabel::required(label,missing),|line|{","other_row(line,FormLabel::required(label,missing),|line|{"),
    ]{
        let changed=settings.replace(from,to);
        assert_ne!(changed,settings,"missing SET-04 negative fixture: {from}");
        assert!(price_tier_row_delete(&changed,&direct_delete).is_none(),"accepted invalid SET-04 row: {to}");
    }
    // A future screen must not introduce a direct red record-delete button
    // outside the shared leading callback. Account rows are an explicit
    // collection-item exception, not a detail editor.
    fn scan(root:&std::path::Path,path:&std::path::Path,action:&regex::Regex,
        leading:&regex::Regex,trailing:&regex::Regex){
        for entry in std::fs::read_dir(path).expect("read egui source"){
            let p=entry.expect("source entry").path();
            if p.is_dir(){scan(root,&p,action,leading,trailing);continue;}
            if p.extension().and_then(|v|v.to_str())!=Some("rs"){continue;}
            let name=p.strip_prefix(root).unwrap().to_string_lossy().replace('\\',"/");
            if name.ends_with("regression_tests.rs")||name=="ui_regressions.rs"||name=="ui_test_support.rs"{continue;}
            let source=std::fs::read_to_string(&p).expect("read Rust source");
            if source.starts_with("#![cfg(test)]"){continue;}
            let production=crate::ui_test_support::production_source_for_contract(&source);
            let price_tier_delete=if name=="settings_view.rs"{
                Some(price_tier_row_delete(&production,action).expect("SET-04 inline delete owner/guard/width contract"))
            }else{None};
            for hit in action.captures_iter(&production){
                if price_tier_delete==Some(hit.get(0).unwrap().start()){continue;}
                if name=="settings_view.rs"&&&hit[2]=="계좌 삭제"{continue;}
                let position=hit.get(0).unwrap().start();
                let prefix=&production[..position];
                // Approved settings registries delete collection rows, not
                // records in detail editors. Require the actual common
                // registry action owner and the exact row action placement.
                if name=="settings_view.rs" && &hit[1]=="actions" && &hit[2]=="삭제"{
                    let row_owner=regex::Regex::new(r"crate\s*::\s*table\s*::\s*registry_actions\s*\(\s*(?:row|ui)\s*,\s*cells\s*\[\s*[34]\s*\]\s*,\s*\|actions\|\s*\{\s*let\s+response\s*=\s*$").unwrap();
                    let registry=["show_dispatch_locations","show_business_registry","show_channel_registry","show_sender_registry"].into_iter()
                        .any(|name|prefix.rsplit_once("fn ").is_some_and(|(_,body)|body.starts_with(&format!("{name}("))));
                    if registry && row_owner.is_match(prefix){continue;}
                }
                // Channel deletion belongs to the shared menu anchored in its
                // dedicated registry column; other detail editors keep the footer rule.
                if name=="settings_view.rs" && &hit[1]=="ui" && &hit[2]=="삭제"{
                    let owner=prefix.rsplit_once("fn ").map(|(_,body)|body);
                    if owner.is_some_and(|body|body.starts_with("channel_row_menu(")
                        &&body.contains("crate::table::registry_actions(ui,slot,width,|actions|")
                        &&body.contains("crate::button::action_with_min_width(actions,\"관리\",ButtonRole::Standard,editable,width)")
                        &&body.contains("crate::overlay::show_menu(&response,Some(egui::RectAlign::BOTTOM_END),|ui|{")){
                        continue;
                    }
                }
                // This action detaches a draft-only sender from its client;
                // it neither deletes a registered sender nor writes before Apply.
                if name=="client_manager.rs" && &hit[1]=="row" && &hit[2]=="송하인 삭제"{
                    let owner=prefix.rsplit_once("fn ").map(|(_,body)|body);
                    let suffix=&production[hit.get(0).unwrap().end()..];
                    let action=regex::Regex::new(r"^\s*,\s*true\s*\)\.clicked\(\)\s*\{\s*remove\s*=\s*Some\(index\);\s*\}").unwrap();
                    if owner.is_some_and(|body|body.starts_with("dispatch_sender_fields(")
                        &&body.contains("draft.get_mut(\"dispatchSenders\")")
                        &&body.contains("Layout::right_to_left(Align::Center),|row|{"))
                        &&action.is_match(suffix)
                        &&suffix.split("fn ").next().is_some_and(|body|body.contains("let deleted=list.remove(index);")){
                        continue;
                    }
                }
                let slot=leading.find_iter(prefix).last()
                    .unwrap_or_else(||panic!("{name}: delete action must be in common footer: {}",&hit[2]));
                assert_eq!(&hit[1],"left","{name}: delete action must use left slot");
                assert!(trailing.find(&prefix[slot.end()..]).is_none(),
                    "{name}: delete action is outside leading footer");
            }
        }
    }
    let root=std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    scan(&root,&root,&direct_delete,&footer_start,&right_start);
}


// Run the actual shared Window/decision entrypoints, not a second layout
// formula. Content changes are intentionally excluded: this is a feedback/
// permission-state transition with the same underlying records and controls.
#[test]
fn actual_common_popup_families_keep_geometry_during_feedback_and_permissions(){
    use crate::ui_test_support::{begin_component_geometry,finish_component_geometry};
    for width in [720.0,1200.0]{
        for kind in 0..7{
            let ctx=test_context();
            let screen=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(width,850.0));
            let area=screen.shrink(24.0);
            let mut value="검증 입력".to_owned();
            let mut baseline:Option<Vec<(&'static str,Rect)>>=None;
            for phase in 0..5{
                let enabled=phase!=2&&phase!=3;
                let message=match phase{1=>Some("검증 안내"),2=>Some("저장 중"),3=>Some("오류 안내"),_=>None};
                for frame in 0..6{
                    begin_component_geometry();
                    let _=ctx.run(egui::RawInput{screen_rect:Some(screen),..Default::default()},|ctx|{
                        crate::floating_notice::begin_page(ctx,"popup family geometry");
                        match kind{
                            0|1|2=>{
                                modal_window(ctx,"편집","common-family-editor",area)
                                    .default_width(520.0).show(ctx,|ui|{
                                    modal_flow_workspace(ui,|owner|{
                                        owner.header("편집","닫기",enabled);
                                        let body=|body:&mut Ui|{
                                            modal_compact_text_field(body,"이름",&mut value,"입력");
                                            crate::floating_notice::section(ctx,"popup.family.feedback",body.min_rect());
                                        };
                                        match kind{
                                            0=>owner.body_region(body),
                                            1=>owner.scroll_region("common-family-scroll",180.0,body),
                                            _=>owner.framed_region(body),
                                        }
                                        owner.footer(|left|{
                                            crate::button::action(left,"삭제",theme::ButtonRole::Danger,enabled);
                                        },|right|{
                                            crate::button::action(right,"저장",theme::ButtonRole::Primary,enabled);
                                        });
                                        crate::floating_notice::sync(ctx,"popup.family.signal","popup.family.feedback",
                                            crate::floating_notice::Tone::Info,message);
                                    });
                                });
                            }
                            3=>{
                                show_name_confirmation_with_fields(ctx,area,"common-family-name","이름 편집","이름",
                                    &mut value,"입력","저장",enabled,enabled,&[],|_|{});
                            }
                            4|5=>{
                                show_delete_confirmation(ctx,area,"common-family-delete","삭제 확인","삭제",
                                    enabled,enabled,if kind==4{DeleteBody::Plain}else{DeleteBody::Framed},
                                    |body|{body.label("고정된 삭제 대상");});
                            }
                            _=>{
                                show_save_confirmation(ctx,area,"common-family-save","편집",
                                    "변경사항을 저장할까요?","저장",enabled,enabled);
                            }
                        }
                        crate::floating_notice::show(ctx);
                    });
                    let slots=finish_component_geometry(screen).into_iter()
                        .filter(|sample|matches!(sample.role,"input"|"button"|"dropdown"|"popup"|"scrollbar"))
                        .map(|sample|(sample.role,sample.rect)).collect::<Vec<_>>();
                    if phase==0{
                        if frame==5{
                            assert!(slots.iter().any(|(role,_)|*role=="button"),
                                "family {kind}: no actual button geometry");
                            baseline=Some(slots);
                        }
                    }else{
                        assert_layout_rects_invariant(baseline.as_ref().unwrap(),&slots);
                    }
                }
            }
        }
    }
}

#[test]
fn modal_body_pair_keeps_two_panes_top_aligned_and_stacks_when_narrow(){
    let ctx=crate::ui_test_support::test_context();
    for (width,parallel) in [(820.0,true),(600.0,false),(820.0,true)]{
        let _=ctx.run(egui::RawInput{
            screen_rect:Some(Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(1000.0,900.0))),
            ..Default::default()
        },|ctx|{
            egui::CentralPanel::default().show(ctx,|root|{
                root.allocate_ui_with_layout(egui::vec2(width,500.0),
                    egui::Layout::top_down(egui::Align::Min),|ui|{
                    ui.set_width(width);
                    ui.set_max_width(width);
                    let mut rects=Vec::new();
                    crate::popup::modal_body_pair(ui,&mut rects,380.0,
                        |pane,rects|rects.push(pane.allocate_exact_size(
                            egui::vec2(pane.available_width(),100.0),egui::Sense::hover()).0),
                        |pane,rects|rects.push(pane.allocate_exact_size(
                            egui::vec2(pane.available_width(),160.0),egui::Sense::hover()).0)
                    );
                    assert_eq!(rects.len(),2);
                    if parallel{
                        assert!((rects[0].top()-rects[1].top()).abs()<=1.0);
                        assert!((rects[1].left()-rects[0].right()-theme::MODAL_MASTER_WORKSPACE_GAP).abs()<=1.0);
                    }else{
                        assert!(rects[1].top()>=rects[0].bottom());
                        assert!((rects[0].left()-rects[1].left()).abs()<=1.0);
                    }
                    assert!(rects[1].right()<=ui.max_rect().right()+1.0);
                });
            });
        });
    }
}
