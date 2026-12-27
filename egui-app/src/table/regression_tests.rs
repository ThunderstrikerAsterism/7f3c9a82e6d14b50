#![cfg(test)]
//! Regression tests owned by the table component.

use eframe::egui::{self,Align,Layout,Rect,Sense,Vec2};

use crate::{theme,typography};

use crate::table::ManagementTableColumnLabel;

use crate::text_fit::{reception_ellipsized_product,reception_compact_quantity};
use crate::ui_layout::{management_toolbar_trailing_rect};


use crate::ui_test_support::{test_context,production_source_for_contract};
use crate::card::*;
// Composite widgets import primitive renderers from their owning modules.





use crate::input::{reception_recipient_inline_cell_editor,reception_inline_cell_editor,reception_freight_inline_cell_editor};
use crate::input::{reception_recipient_text_edit_for_test,reception_freight_money_readonly};



// Shared table primitives used by reception and other composite widgets.
use crate::table::{management_client_column_widths,management_client_column_edges,reception_item_columns,reception_item_text_clip,reception_item_value_origin,management_table_container_style,management_table_row_body};
use crate::table::column_span;
use crate::table::{management_table_data_width};
use crate::table::{virtual_fixed_rows,management_fixed_table_scroll_area,management_remaining_predivider_gap};

#[cfg(test)]
mod management_table_container_style_tests{
    use super::*;
    #[test]
    fn narrow_fixed_table_reserves_horizontal_rail_on_every_frame(){
        for (width,content_width) in [(450.0,700.0),(450.0,440.0)]{
            let ctx=test_context();
            let mut baseline:Option<Rect>=None;
            for count in [0,0,1,1,65,65,0,0]{
                let _=ctx.run(egui::RawInput{
                    screen_rect:Some(Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(900.0,700.0))),
                    ..Default::default()
                },|ctx|{
                    egui::CentralPanel::default().show(ctx,|root|{
                        root.allocate_ui_with_layout(Vec2::new(width,240.0),
                            Layout::top_down(Align::Min),|ui|{
                            ui.set_max_width(width);
                            management_table_container_style(ui);
                            let scroll=management_fixed_table_scroll_area(ui,content_width)
                                .id_salt("fixed-management-rail-test")
                                .max_height(240.0).auto_shrink([false,false]);
                            let output=virtual_fixed_rows(scroll,ui,content_width,42.0,count,
                                |rows,visible|{
                                    for _ in visible{
                                        rows.allocate_exact_size(Vec2::new(content_width,42.0),Sense::hover());
                                    }
                                });
                            assert!(output.inner_rect.is_positive());
                            if let Some(rect)=baseline{
                                assert!((rect.top()-output.inner_rect.top()).abs()<=0.5);
                                assert!((rect.bottom()-output.inner_rect.bottom()).abs()<=0.5,
                                    "row count {count}: {rect:?} -> {:?}",output.inner_rect);
                            }else{baseline=Some(output.inner_rect);}
                            if count==0{assert_eq!(output.content_size.y,0.0);}
                        });
                    });
                });
            }
        }
    }

    #[test]
    fn container_and_row_body_preserve_reference_metrics(){
        let ctx=test_context();
        let _=ctx.run(egui::RawInput::default(),|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                ui.spacing_mut().item_spacing.y=7.0;
                ui.spacing_mut().item_spacing.x=13.0;
                let original_scroll=ui.spacing().scroll.clone();
                let old=management_table_container_style(ui);
                let expected=crate::scrollbar::management_table_scroll_style();
                assert_eq!(ui.spacing().item_spacing.y,0.0);
                assert_eq!(ui.spacing().item_spacing.x,13.0);
                assert_eq!(ui.spacing().scroll.bar_width,expected.bar_width);
                assert_eq!(ui.spacing().scroll.allocated_width(),expected.allocated_width());
                assert_eq!(ui.spacing().scroll.bar_inner_margin,expected.bar_inner_margin);
                assert_eq!(ui.spacing().scroll.bar_outer_margin,expected.bar_outer_margin);
                crate::table::restore_management_table_style(ui,old);
                assert_eq!(ui.spacing().item_spacing.y,7.0);
                assert_eq!(ui.spacing().scroll.bar_width,original_scroll.bar_width);
                assert_eq!(ui.spacing().scroll.bar_inner_margin,original_scroll.bar_inner_margin);
                assert_eq!(ui.spacing().scroll.bar_outer_margin,original_scroll.bar_outer_margin);
                assert_eq!(ui.spacing().scroll.handle_min_length,original_scroll.handle_min_length);
                management_table_row_body(ui,420.0);
                assert!(ui.min_rect().width()>=420.0);
                assert_eq!(ui.spacing().item_spacing.y,0.0);
            });
        });
    }
}


#[test]
fn minimum_row_worksheet_preserves_viewport_and_never_dispatches_placeholder_cells(){
    let ctx=test_context();
    let screen=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(900.0,900.0));
    let height=10.0*theme::MANAGEMENT_COMPACT_ROW_HEIGHT;
    let mut baseline:Option<Rect>=None;
    for count in [0usize,0,1,5,10,11,20,10,1,0]{
        let _=ctx.run(egui::RawInput{screen_rect:Some(screen),..Default::default()},|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                ui.allocate_ui_with_layout(Vec2::new(440.0,600.0),Layout::top_down(Align::Min),|slot|{
                    slot.set_width(440.0);
                    slot.set_max_width(440.0);
                    let mut real_rows=Vec::new();
                    let viewport=crate::table::registry_table_min_rows(
                        slot,"minimum-worksheet",["수량","운임"],[92.0,140.0],10,count,
                        |index|{assert!(index<count);false},
                        |_,_,index,_|{assert!(index<count);real_rows.push(index);}
                    );
                    assert!((viewport.height()-height).abs()<=1.0,
                        "count {count}: {viewport:?}");
                    if let Some(old)=baseline{
                        assert!((old.top()-viewport.top()).abs()<=1.0);
                        assert!((old.bottom()-viewport.bottom()).abs()<=1.0);
                    }else{baseline=Some(viewport);}
                    if count<=10{assert_eq!(real_rows,(0..count).collect::<Vec<_>>());}
                    else{assert!(real_rows.len()>=10);}
                });
            });
        });
    }
}

#[test]
fn minimum_row_worksheet_does_not_collapse_inside_short_parent_scroll(){
    let ctx=test_context();
    let screen=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(900.0,280.0));
    let height=10.0*theme::MANAGEMENT_COMPACT_ROW_HEIGHT;
    for count in [0usize,1,10,11]{
        let _=ctx.run(egui::RawInput{screen_rect:Some(screen),..Default::default()},|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                egui::ScrollArea::vertical().max_height(140.0).show(ui,|body|{
                    body.horizontal(|row|{
                        row.vertical(|slot|{
                            let viewport=crate::table::registry_table_min_rows(
                                slot,"short-parent-worksheet",["수량","운임"],[92.0,140.0],
                                10,count,|_|false,|_,_,_,_|{}
                            );
                            assert!((viewport.height()-height).abs()<=1.0,
                                "nested worksheet lost its ten-row height: {viewport:?}");
                        });
                    });
                });
            });
        });
    }
}

#[cfg(test)]
#[test]
fn management_table_outline_keeps_header_width_and_viewport_bottom(){
    let header=Rect::from_min_max(egui::pos2(20.0,40.0),egui::pos2(420.0,76.0));
    let body=Rect::from_min_max(egui::pos2(20.0,76.0),egui::pos2(410.0,300.0));
    assert_eq!(crate::table::outline_bounds(header,body),
        Rect::from_min_max(header.min,egui::pos2(420.0,300.0)));
    assert_eq!(crate::table::outline_bounds(header,header),header);
}

#[cfg(test)]
mod management_client_column_divider_tests{
    use super::*;
    #[test]
    fn address_gains_all_extra_width(){
        assert_eq!(management_client_column_widths(900.0),
            [172.0,224.0,154.0,350.0]);
        assert_eq!(management_client_column_widths(1200.0),
            [172.0,524.0,154.0,350.0]);
    }
    #[test]
    fn header_and_rows_share_four_column_edges(){
        assert_eq!(management_client_column_edges(0.0,900.0),
            [172.0,396.0,550.0]);
        assert_eq!(management_client_column_edges(-20.0,900.0),
            [152.0,376.0,530.0]);
    }
    #[test]
    fn boundaries_are_ordered_and_inside_table(){
        for width in [theme::MANAGEMENT_CLIENT_TABLE_MIN_WIDTH,900.0,1200.0]{
            let edges=management_client_column_edges(25.0,width);
            assert!(edges[0]>25.0);
            assert!(edges[1]>edges[0]);
            assert!(edges[2]>edges[1]);
            assert!(edges[2]<25.0+width);
        }
    }
}

#[cfg(test)]
mod management_readonly_table_contract_tests {
    use super::*;

    #[test]
    fn shared_column_span_includes_only_inter_column_gaps(){
        assert_eq!(
            column_span(&[86.0,52.0,200.0,70.0,300.0],theme::SPACE_8),
            740.0
        );
        assert_eq!(column_span(&[120.0],theme::SPACE_8),120.0);
        assert_eq!(column_span(&[],theme::SPACE_8),0.0);
        assert_eq!(column_span(&[120.0,80.0],0.0),200.0);
        assert_eq!(column_span(&[120.0,80.0],12.0),212.0);
    }

    #[test]
    fn read_only_table_rendered_rows_touch_at_shared_compact_height(){
        assert_eq!(theme::MANAGEMENT_COMPACT_ROW_HEIGHT,42.0);
        let ctx=test_context();
        let rows=vec![vec!["first".to_owned()],vec!["second".to_owned()],vec!["third".to_owned()]];
        crate::ui_test_support::TRACE.with(|trace|*trace.borrow_mut()=Some(Vec::new()));
        let _=ctx.run(egui::RawInput{
            screen_rect:Some(Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(900.0,500.0))),
            ..Default::default()
        },|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                crate::table::management_readonly_table(ui,"readonly-compact-test",
                    &["name"],&rows,180.0,&[],|width|vec![width]);
            });
        });
        let samples=crate::ui_test_support::TRACE.with(|trace|trace.borrow_mut().take().unwrap());
        let measured=samples.iter().filter(|(kind,_)|*kind=="readonly data row")
            .map(|(_,rect)|*rect).collect::<Vec<_>>();
        assert_eq!(measured.len(),3);
        for row in &measured{
            assert!((row.height()-theme::MANAGEMENT_COMPACT_ROW_HEIGHT).abs()<=0.5);
        }
        for pair in measured.windows(2){
            assert!((pair[1].top()-pair[0].bottom()).abs()<=0.5);
        }
    }
}

#[cfg(test)]
mod management_toolbar_geometry_tests {
    use super::*;
    #[test]
    fn all_freight_headers_share_34pt_text_area_and_2pt_bottom_rule(){
        let ctx=egui::Context::default();
        let mut observed=None;
        let _=ctx.run(egui::RawInput::default(),|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                let header=Rect::from_min_size(
                    egui::pos2(16.0,216.0),Vec2::new(900.0,36.0)
                );
                let content=Rect::from_min_max(
                    header.min,egui::pos2(header.right()-10.0,header.bottom())
                );
                let text=crate::table::master_header_begin(ui,header,content);
                crate::table::header_finish(ui,header);
                observed=Some((header,content,text));
            });
        });
        let (header,content,text)=observed.expect("header geometry");
        assert_eq!(text.top(),header.top());
        assert_eq!(text.bottom(),header.bottom()-2.0);
        assert_eq!(text.height(),34.0);
        assert_eq!(text.right(),content.right());
        assert_eq!(header.center().y-text.center().y,1.0,
            "full-height centering must not be reused");
        assert_eq!(theme::MANAGEMENT_TABLE_HEADER_OUTLINE_HEIGHT,2.0);
    }

    #[test]
    fn master_table_keeps_symmetric_padding_without_moving_card_border(){
        let outer_height=800.0;
        let regular=management_card_min_height_for_insets(
            outer_height,theme::SECTION_PADDING,theme::SECTION_PADDING
        );
        let master=management_card_min_height_for_insets(
            outer_height,theme::SECTION_PADDING,
            theme::MANAGEMENT_MASTER_TABLE_BOTTOM_PADDING
        );
        assert_eq!(master,regular);
        assert_eq!(theme::MANAGEMENT_MASTER_TABLE_BOTTOM_PADDING,
            theme::SECTION_PADDING);
        let regular_outer=regular+2.0*theme::FRAME_STROKE_WIDTH
            +2.0*theme::SECTION_PADDING;
        let master_outer=master+2.0*theme::FRAME_STROKE_WIDTH
            +theme::SECTION_PADDING
            +theme::MANAGEMENT_MASTER_TABLE_BOTTOM_PADDING;
        assert_eq!(regular_outer,outer_height);
        assert_eq!(master_outer,outer_height);
    }

    #[test]
    fn product_name_column_header_has_one_short_shared_label(){
        // Freight Assignment and Product List must both use this semantic
        // column label; the product-description value stays in the row.
        assert_eq!(ManagementTableColumnLabel::ProductName.text(),"상품명");
    }


    #[test]
    fn recipient_focus_preserves_original_cell_geometry_and_contact_font_token(){
        let ctx=egui::Context::default();
        let mut measured=Vec::new();
        let _=ctx.run(egui::RawInput::default(),|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                for (phone,value) in [
                    (false,"김준희"),(false,"전라남도 순천시"),
                    (true,"010-4801-4727"),(true,"061-123-4567"),
                    (false,"문 앞에 놓아주세요")
                ]{
                    let mut readonly=value.to_owned();
                    let original=ui.add_sized(
                        Vec2::new(260.0,theme::INPUT_HEIGHT),
                        reception_recipient_text_edit_for_test(
                            ui,&mut readonly,260.0,false,phone
                        ).interactive(false)
                    );
                    let before=ui.available_rect_before_wrap().min;
                    let mut editing=value.to_owned();
                    let active=reception_recipient_inline_cell_editor(
                        ui,original.rect,original.interact_rect,&mut editing,false,None,phone,false
                    );
                    measured.push((original.rect,active.rect,before,
                        ui.available_rect_before_wrap().min));
                }
            });
        });
        for (original,focused,before,after) in measured{
            assert_eq!(focused,original,
                "focused recipient editor must not move or shrink its text box");
            assert_eq!(before,after,
                "focused recipient editor must not add another layout row");
        }
        assert_eq!(
            typography::data_value_font(
                typography::DataValueKind::Phone,
                typography::DataValueContext::Reception
            ),
            egui::FontId::proportional(typography::FONT_RECEPTION_RECIPIENT_TEXT)
        );
    }

    #[test]
    fn freight_focus_preserves_amount_height_and_bottom_inset(){
        let ctx=egui::Context::default();
        let mut measured=None;
        let _=ctx.run(egui::RawInput::default(),|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                let mut readonly="6,000".to_owned();
                let original=reception_freight_money_readonly(ui,&mut readonly,false);
                let before=ui.available_rect_before_wrap().min;
                let mut editing="6000".to_owned();
                let active=reception_freight_inline_cell_editor(
                    ui,original.rect,&mut editing,false,None
                );
                measured=Some((original.rect,active.rect,before,
                    ui.available_rect_before_wrap().min));
            });
        });
        let (original,focused,before,after)=measured.expect("freight geometry");
        assert_eq!(original,focused);
        assert_eq!(original.height(),theme::ACTION_STANDARD_HEIGHT,"freight input must match the adjoining payment selector");
        assert_eq!(original.width(),104.0,"approved freight editor width");
        assert_eq!(before,after,
            "freight focus cannot consume the following row's vertical padding");
    }

    #[test]
    fn inline_editor_is_in_original_cell_and_never_adds_a_layout_row(){
        let ctx=egui::Context::default();
        let mut measured=None;
        let _=ctx.run(egui::RawInput::default(),|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                let (cell,_)=ui.allocate_exact_size(
                    Vec2::new(240.0,theme::INPUT_HEIGHT),Sense::click()
                );
                let before=ui.available_rect_before_wrap().min;
                let mut text="바로 편집".to_owned();
                let response=reception_inline_cell_editor(
                    ui,cell,&mut text,false,None
                );
                let after=ui.available_rect_before_wrap().min;
                measured=Some((cell,response.rect,before,after));
            });
        });
        let (cell,input,before,after)=measured.expect("inline input layout");
        assert!(cell.contains(input.min) && cell.contains(input.max));
        assert_eq!(before,after,"inline TextEdit must not create a second row");
        assert_eq!(input.height(),cell.height()-2.0*theme::SPACE_2);
    }

    #[test]
    fn reception_item_editors_keep_rendered_title_digits_and_units_on_the_original_anchors(){
        use crate::input::{reception_item_numeric_editor,ReceptionNumericCell};
        use crate::ui_test_support::painted_text_rects;
        let ctx=test_context();
        let mut cells=Vec::new();
        let mut draw=|focused:Option<usize>|ctx.run(egui::RawInput{
            screen_rect:Some(Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(580.0,240.0))),
            ..Default::default()
        },|ctx|egui::CentralPanel::default().show(ctx,|ui|{
            let row=crate::composite_reception::reception_item_row(ui,"BD 709 / 블랙","1개","53,000원",
                [false;3],true,true);
            let rects=[row.product.rect,row.quantity.rect,row.amount.rect];
            match focused{
                Some(0)=>{let mut value="BD 709 / 블랙".to_owned();
                    reception_inline_cell_editor(ui,rects[0],&mut value,true,Some(rects[0].center()));}
                Some(1)=>{let mut value="1".to_owned();
                    reception_item_numeric_editor(ui,rects[1],&mut value,true,Some(rects[1].center()),ReceptionNumericCell::Quantity);}
                Some(2)=>{let mut value="53000".to_owned();
                    reception_item_numeric_editor(ui,rects[2],&mut value,true,Some(rects[2].center()),ReceptionNumericCell::Money);}
                _=>{}
            }
            cells.push(rects);
        }).inner);
        let rest=draw(None);
        for (i,labels) in [(0,&["BD 709 / 블랙"][..]),(1,&["1","개"][..]),(2,&["53,000","원"][..])]{
            let active=draw(Some(i));
            for text in labels{
                let parked=painted_text_rects(&rest,text);
                let focused=painted_text_rects(&active,text);
                assert_eq!(parked.len(),1,"one resting glyph run: {text}");
                assert!(focused.len()>=2,"inline glyph run absent: {text}");
                let edited=focused.last().unwrap().0;
                let former=parked[0].0;
                assert!((edited.min-former.min).length()<=0.75 && (edited.max-former.max).length()<=0.75,
                    "{text} moves: resting {former:?}, focused {edited:?}");
            }
        }
        assert!(cells.iter().all(|rects|*rects==cells[0]),"focus cannot move the three cell hit boxes");
    }

    #[test]
    fn reception_item_amount_uses_the_same_local_hover_as_the_other_editable_cells(){
        let ctx=test_context();
        let mut cells=[Rect::NOTHING;3];
        let mut draw=|pointer:Option<egui::Pos2>,editable|{
            let output=ctx.run(egui::RawInput{
                screen_rect:Some(Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(580.0,240.0))),
                events:pointer.map(egui::Event::PointerMoved).into_iter().collect(),..Default::default()
            },|ctx|{egui::CentralPanel::default().show(ctx,|ui|{
                // No source text links: calculated prices still get pointer feedback.
                let row=crate::composite_reception::reception_item_row(ui,"BD 709","1개","53,000원",
                    [false;3],editable,true);
                cells=[row.product.rect,row.quantity.rect,row.amount.rect];
            });});
            (output,cells)
        };
        let (_,sample)=draw(None,true);
        let fill=crate::highlight::palette(crate::highlight::Role::Hover).fill.unwrap();
        for cell in sample{
            for editable in [true,false]{
                // The preceding frame owns egui's hit map.
                let _=draw(Some(cell.center()),editable);
                let (output,_)=draw(Some(cell.center()),editable);
                assert_eq!(output.shapes.iter().any(|shape|matches!(&shape.shape,
                    egui::Shape::Rect(r) if r.fill==fill && (r.rect.center()-cell.center()).length()<1.0)),
                    editable,"local hover at {cell:?}");
            }
        }
    }

    #[test]
    fn reception_value_origins_share_vertical_center_and_right_edge() {
        let cell=Rect::from_min_size(
            egui::pos2(10.0,104.0),Vec2::new(76.0,34.0)
        );
        let quantity=reception_item_value_origin(cell,Vec2::new(42.0,19.0),true);
        let short=reception_item_value_origin(cell,Vec2::new(10.0,19.0),true);
        let product=reception_item_value_origin(cell,Vec2::new(65.0,19.0),false);
        assert_eq!(quantity.x+42.0,cell.right());
        assert_eq!(short.x+10.0,cell.right());
        assert_eq!(product.x,cell.left());
        for pos in [quantity,short,product] {
            assert_eq!(pos.y+19.0/2.0,cell.center().y);
        }
    }

    #[test]
    fn reception_product_text_keeps_eight_point_gaps_on_both_sides() {
        let row=Rect::from_min_size(
            egui::pos2(0.0,0.0),Vec2::new(480.0,42.0)
        );
        let columns=reception_item_columns(row,false);
        let highlighted=columns[0].shrink2(
            egui::vec2(theme::SPACE_4,theme::SPACE_4)
        );
        let row_text=reception_item_text_clip(
            highlighted.shrink2(egui::vec2(theme::SPACE_4,0.0)),0
        );
        let header_text=reception_item_text_clip(
            columns[0].shrink2(egui::vec2(theme::SPACE_8,0.0)),0
        );
        assert_eq!(row_text.left()-highlighted.left(),theme::SPACE_8);
        assert_eq!(highlighted.right()-row_text.right(),theme::SPACE_8);
        assert_eq!(row_text.left(),header_text.left());
        assert_eq!(row_text.right(),header_text.right());
        assert_eq!(
            reception_item_text_clip(columns[1],1),columns[1]
        );
        assert_eq!(
            reception_item_text_clip(columns[2],2),columns[2]
        );
    }

    #[test]
    fn item_list_reserves_the_scrollbar_before_measuring_three_columns(){
        let gutter=crate::scrollbar::management_table_scroll_style().allocated_width();
        assert!(gutter>0.0);
        // A 1080p desktop can leave ~480-520pt for this docked card.
        // Adding the fifth, tenth or twentieth row must NOT change the
        // declared table width when the vertical scrollbar appears.
        for viewport in [480.0,500.0,520.0,700.0] {
            let content=management_table_data_width(
                viewport,gutter,theme::RECEPTION_ITEMS_MIN_TABLE_WIDTH
            );
            assert_eq!(content,viewport-gutter);
            assert!(content>=theme::RECEPTION_ITEMS_MIN_TABLE_WIDTH);
            let columns=reception_item_columns(
                Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(content,42.0)),false
            );
            assert_eq!(columns[2].right(),content);
            assert_eq!(columns[1].width(),theme::RECEPTION_ITEMS_QTY_WIDTH);
            assert_eq!(columns[2].width(),theme::RECEPTION_ITEMS_AMOUNT_MAX_WIDTH);
        }
        // Horizontal scrolling is correct only when there is not enough
        // width for the three approved minimum columns PLUS the rail.
        let narrow=theme::RECEPTION_ITEMS_MIN_TABLE_WIDTH+gutter-1.0;
        assert_eq!(
            management_table_data_width(
                narrow,gutter,theme::RECEPTION_ITEMS_MIN_TABLE_WIDTH
            ),theme::RECEPTION_ITEMS_MIN_TABLE_WIDTH
        );
    }

    #[test]
    fn reception_item_columns_keep_numeric_widths_on_resize() {
        // Header and every row use the same reserved width; no data value
        // changes the column geometry.
        for viewport in [220.0,350.0,392.0,520.0,820.0] {
            let width=management_table_data_width(viewport,0.0,theme::RECEPTION_ITEMS_MIN_TABLE_WIDTH);
            let area=Rect::from_min_size(
                egui::pos2(0.0,0.0),Vec2::new(width,42.0)
            );
            let [product,quantity,amount]=reception_item_columns(area,false);
            assert_eq!(quantity.width(),theme::RECEPTION_ITEMS_QTY_WIDTH);
            assert_eq!(amount.width(),theme::RECEPTION_ITEMS_AMOUNT_MAX_WIDTH);
            assert!(product.width()>=180.0,"approved minimum product column width");
            assert_eq!(product.right(),quantity.left());
            assert_eq!(quantity.right(),amount.left());
            assert_eq!(amount.right(),area.right());
        }
        assert_eq!(management_table_data_width(220.0,0.0,theme::RECEPTION_ITEMS_MIN_TABLE_WIDTH),
            theme::RECEPTION_ITEMS_MIN_TABLE_WIDTH);
    }

    #[test]
    fn reception_quantity_displays_up_to_999_then_uses_compact_indicator() {
        assert_eq!(reception_compact_quantity("1개"),"1개");
        assert_eq!(reception_compact_quantity("999개"),"999개");
        assert_eq!(reception_compact_quantity("1000개"),"999+");
        assert_eq!(reception_compact_quantity("12345개"),"999+");
        assert_eq!(reception_compact_quantity("—"),"—");
        assert_eq!(reception_compact_quantity("0개"),"0개");
        let row=Rect::from_min_size(egui::pos2(0.0,0.0),Vec2::new(600.0,42.0));
        let columns=reception_item_columns(row,false);
        assert_eq!(columns[1].width(),theme::RECEPTION_ITEMS_QTY_WIDTH);
        assert_eq!(columns[2].width(),theme::RECEPTION_ITEMS_AMOUNT_MAX_WIDTH);
    }

    #[test]
    fn reception_product_ellipsis_respects_width_and_korean_boundaries() {
        let measure=|value:&str|value.chars().count() as f32;
        assert_eq!(reception_ellipsized_product("연주용보면대708-1",5.0,measure),"연주용보…");
        assert_eq!(reception_ellipsized_product("짧은품목",8.0,measure),"짧은품목");
        assert_eq!(reception_ellipsized_product("긴품목",1.0,measure),"…");
        assert_eq!(reception_ellipsized_product("긴품목",0.5,measure),"");
        assert_eq!(reception_ellipsized_product("긴품목",0.0,measure),"");
    }


    #[test]
    fn management_table_scroll_policy_is_identical_for_every_table(){
        assert_eq!(theme::MANAGEMENT_TABLE_SCROLL_RAIL_EXTENSION,0.0);
        assert_eq!(theme::MANAGEMENT_TABLE_SCROLL_TRACK_BOTTOM_INSET,0.0);
        // Assert native allocation and actual frame paint, not a mock track.
        for scale in [1.0,1.25,1.5,2.0]{
            for (width,minimum,horizontal) in [(600.0,350.0,false),(280.0,350.0,true)]{
                let ctx=test_context();ctx.set_pixels_per_point(scale);
                for count in [0,1,10,11,100]{
                    for frame_index in 0..3{
                        let mut actual=None;
                        let output=ctx.run(egui::RawInput{
                            screen_rect:Some(Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(1200.0,900.0))),
                            ..Default::default()},|ctx|{
                            egui::CentralPanel::default().show(ctx,|root|{
                                root.allocate_ui_with_layout(Vec2::new(width,500.0),Layout::top_down(Align::Min),|ui|{
                                    ui.set_width(width);ui.set_max_width(width);
                                    management_table_container_style(ui);
                                    crate::table::show(ui,crate::table::Header::List(minimum),|ui,layout|{
                                        let result=crate::table::fixed_rows(ui,crate::table::Viewport{
                                            width:layout.table_width,height:240.0
                                        },"actual-native-table-body",42.0,count,|body,range|{
                                            for _ in range{body.allocate_exact_size(Vec2::new(layout.table_width,42.0),Sense::hover());}
                                        });
                                        let allocated_bottom=ui.cursor().top()-ui.spacing().item_spacing.y;
                                        actual=Some((result.inner_rect,allocated_bottom,layout.header_rect));
                                        (result.geometry,())
                                    });
                                });
                            });
                        });
                        if frame_index<2{continue;}
                        let (inner,outer_bottom,header)=actual.expect("native table body");
                        let bar=outer_bottom-inner.bottom();
                        assert!((bar-if horizontal{10.0}else{0.0}).abs()<=0.5,
                            "native rail height at scale {scale}, count {count}: {bar}");
                        let expected=Rect::from_min_max(header.min,egui::pos2(header.right(),outer_bottom));
                        assert!(output.shapes.iter().any(|shape|matches!(&shape.shape,egui::Shape::Rect(r)
                            if r.stroke.color==theme::border_ink(theme::BorderRole::Standard)&&r.stroke.width>0.0
                            &&(r.rect.min-expected.min).length()<=0.5&&(r.rect.max-expected.max).length()<=0.5)),
                            "perimeter must follow native outer allocation {expected:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn list_and_master_table_gutters_reserve_only_native_scrollbar_width() {
        // CONFLICT-003=A. Every role uses the same 10pt allocation;
        // none adds the previous 4pt between data and the rail.
        for (viewport,minimum) in [
            (900.0,900.0),(1100.0,1100.0),(1440.0,942.0),
            (1440.0,1242.0),
        ] {
            let native_gutter=10.0;
            let data_width=management_table_data_width(
                viewport,native_gutter,minimum
            );
            if viewport-native_gutter>=minimum {
                assert!((data_width+native_gutter-viewport).abs()<0.01);
            }else{
                assert!((data_width-minimum).abs()<0.01);
            }
        }
    }

    #[test]
    fn toolbar_to_header_transition_remains_25pt_with_preexisting_inset() {
        let top=theme::SECTION_DIVIDER_GAP;
        let rule=theme::SOFT_DIVIDER_WIDTH;
        let bottom=theme::SECTION_DIVIDER_GAP;
        assert_eq!(top+rule+bottom,25.0);
        let existing_toolbar_inset=theme::SPACE_8;
        let remaining=management_remaining_predivider_gap(existing_toolbar_inset);
        assert_eq!(remaining,4.0);
        assert_eq!(existing_toolbar_inset+remaining+rule+bottom,25.0);
        assert_eq!(management_remaining_predivider_gap(0.0),12.0);
    }


    #[test]
    fn trailing_slot_ends_at_card_inner_edge_without_scrollbar_subtraction() {
        for width in [400.0, 704.0, 1280.0] {
            let toolbar=Rect::from_min_size(
                egui::pos2(16.0,216.0),Vec2::new(width,124.0)
            );
            let bulk=management_toolbar_trailing_rect(toolbar,500.0,0.0,36.0);
            let dates=management_toolbar_trailing_rect(toolbar,704.0,44.0,80.0);
            for slot in [bulk,dates] {
                assert!((slot.right()-toolbar.right()).abs()<0.01);
                assert!(slot.left()>=toolbar.left()-0.01);
                assert!(slot.right()<=toolbar.right()+0.01);
            }
        }
    }
}

#[cfg(test)]
mod shared_ui_base_113_contract_tests {
    use super::*;
    #[test]
    fn managed_table_screens_use_shared_scroll_constructor(){
        for (name,source) in [
            ("product",include_str!("../product_manager.rs")),
            ("client",include_str!("../client_manager.rs")),
            ("client chooser",include_str!("../client_chooser.rs")),
            ("excel",include_str!("../excel_manager.rs")),
            ("settlement",include_str!("../daily_settlement_manager.rs")),
            ("history",include_str!("../order_history_manager.rs")),
        ]{
            let production=production_source_for_contract(source);
            assert!(["crate::table::fixed_rows(",
                "crate::table::fixed_rows_snapshot(","crate::table::variable_rows_snapshot("]
                .iter().any(|call|production.contains(*call)),"{name}");
            assert!(!production.contains("egui::ScrollArea::both()"),"{name}: local table scroll");
        }
    }
    #[test]
    fn all_live_table_surfaces_use_common_container(){
        for (name,source,entry) in [
            ("client chooser",include_str!("../client_chooser.rs"),"crate::table::show("),
            ("client",include_str!("../client_manager.rs"),"crate::table::show("),
            ("product",include_str!("../product_manager.rs"),"crate::table::show("),
            ("history",include_str!("../order_history_manager.rs"),"crate::table::show("),
            ("settlement",include_str!("../daily_settlement_manager.rs"),"crate::table::show("),
            ("excel",include_str!("../excel_manager.rs"),"crate::table::show("),
            ("brand",include_str!("../brand_manager.rs"),"crate::table::registry_table("),
            ("alias",include_str!("../alias_manager.rs"),"crate::table::registry_table("),
            ("model",include_str!("../model_group_manager.rs"),"crate::table::registry_table("),
            ("freight",include_str!("../freight_manager.rs"),"crate::table::show("),
            ("workflow",include_str!("../workflow_board_ui.rs"),"crate::composite_workflow::workflow_details("),
            ("reception",include_str!("../main.rs"),"crate::table::inline("),
            ("manual",include_str!("../manual_workspace.rs"),"crate::table::inline("),
        ]{
            assert!(source.contains(entry),"{name}: missing common table container");
            assert!(!source.contains("::finish_reception_items_table("),"{name}: local table finalization");
        }
        // Workflow intentionally uses shared shipment cards rather than the
        // history columns. The base card and hover preview reach this same owner.
        let workflow=production_source_for_contract(include_str!("../workflow_board_ui.rs"));
        let composition=production_source_for_contract(include_str!("../composite_workflow.rs"));
        fn workflow_details_contract(workflow:&str,composition:&str)->bool{
            let Some((_,tail))=composition.split_once("fn workflow_details<")else{return false;};
            let Some((owner,_))=tail.split_once("fn workflow_shipment_row(")else{return false;};
            workflow.matches("crate::composite_workflow::workflow_details(ui,|ui|{").count()==2
                &&!workflow.contains("crate::table::inline(")
                &&owner.matches("body(details)").count()==1
                &&owner.contains("details.apply_shared_width(")
                &&!owner.contains("crate::table::inline(")
        }
        assert!(workflow_details_contract(&workflow,&composition),"workflow: delegated shipment card owner");
        let changed=workflow.replacen("crate::composite_workflow::workflow_details(ui,|ui|{","ui.scope(|ui|{",1);
        assert_ne!(changed,workflow);
        assert!(!workflow_details_contract(&changed,&composition));
        let changed=composition.replacen("body(details)","body(ui)",1);
        assert_ne!(changed,composition);
        assert!(!workflow_details_contract(&workflow,&changed));

    }
    #[test]
    fn registry_tables_share_fixed_column_geometry(){
        let shared=include_str!("mod.rs");
        // Both registry entry points must use the same geometry owner.
        let registry=shared.split("pub(crate) fn registry_table<").nth(1).unwrap()
            .split("pub(crate) fn registry_table_min_rows<").next().unwrap();
        let worksheet=shared.split("pub(crate) fn registry_table_min_rows<").nth(1).unwrap()
            .split("fn registry_table_inner<").next().unwrap();
        assert!(registry.contains("registry_table_inner("));
        assert!(worksheet.contains("registry_table_inner("));
        let inner=shared.split("fn registry_table_inner<").nth(1).unwrap()
            .split("pub(crate) fn registry_cell(").next().unwrap();
        for required in ["crate::table::show(","crate::table::header_columns(",
            "fixed_rows_with_minimum_height(","crate::table::fixed_row("]{
            assert!(inner.contains(required),"{required}");
        }
        let shared_rows=shared.split("fn fixed_rows_with_minimum_height<").nth(1).unwrap()
            .split("pub(crate) fn variable_rows_snapshot<").next().unwrap();
        assert!(shared_rows.contains("virtual_fixed_rows("));
        assert!(shared_rows.contains("viewport_scroll("));
        let cell=shared.split("pub(crate) fn registry_cell(").nth(1).unwrap()
            .split("pub(crate) fn paint_tag_blocks(").next().unwrap();
        assert!(cell.contains("crate::table::paint_management_text_cell("));
        for source in [include_str!("../brand_manager.rs"),include_str!("../alias_manager.rs"),
            include_str!("../model_group_manager.rs")]{
            let production=production_source_for_contract(source);
            assert!(production.contains("crate::table::registry_table("));
            assert!(!production.contains("crate::table::register_rows("));
        }
    }
    #[test]
    fn standard_text_cells_and_history_header_use_shared_painters(){
        // Normal and state-aware text cells share the same painter.
        // Settlement must retain its semantic text state; do not replace
        // that production call just to satisfy an obsolete string check.
        for (name,source,required) in [
            ("product",include_str!("../product_manager.rs"),"crate::table::management_data_cell("),
            ("excel",include_str!("../excel_manager.rs"),"crate::table::management_data_cell("),
            ("settlement",include_str!("../daily_settlement_manager.rs"),"crate::table::management_data_cell("),
        ]{
            assert!(production_source_for_contract(source).contains(required),"{name}: missing {required}");
        }
        let shared=include_str!("mod.rs");
        let settlement=production_source_for_contract(include_str!("../daily_settlement_manager.rs"));
        assert!(settlement.contains("states[column],crate::table::ManagementCellInset::Standard"),
            "settlement must forward its semantic row state");
        let data=shared.split("pub(crate) fn management_data_cell(").nth(1).unwrap()
            .split("pub(crate) fn management_shortened_data_cell(").next().unwrap();
        assert!(data.contains("paint_management_text_cell_with_state("));
        assert!(data.contains("text,text,role,align,id,false,state)"));
        let normal=shared.split("fn paint_management_text_cell(").nth(1).unwrap()
            .split("fn paint_management_text_cell_with_state(").next().unwrap();
        assert!(normal.contains("paint_management_text_cell_with_state("),"normal cell must delegate to state-aware owner");
        let stateful=shared.split("fn paint_management_text_cell_with_state(").nth(1).unwrap()
            .split("fn paint_management_status_cell(").next().unwrap();
        assert!(stateful.contains("paint_management_caption("),"state-aware cell must use common caption painter");
        for source in [include_str!("../order_history_manager.rs"),include_str!("../excel_manager.rs"),
            include_str!("../daily_settlement_manager.rs")]{
            let production=production_source_for_contract(source);
            assert!(production.contains("crate::table::header_columns("));
            assert!(!production.contains("components::management_master_header_finish("));
        }
        let history=production_source_for_contract(include_str!("../order_history_manager.rs"));
        for entry in ["history_data_text","history_center_text"]{
            assert!(history.contains(&format!("crate::table::{entry}(")));
        }
        let data=shared.split("pub(crate) fn history_data_text(").nth(1).unwrap()
            .split("fn history_data_text_with_state(").next().unwrap();
        assert!(data.contains("history_data_text_with_state("));
        let stateful=shared.split("fn history_data_text_with_state(").nth(1).unwrap()
            .split("pub(crate) fn history_center_text(").next().unwrap();
        assert!(stateful.contains("paint_table_galley("));
        let centered=shared.split("pub(crate) fn history_center_text(").nth(1).unwrap()
            .split("fn history_caption_text(").next().unwrap();
        assert!(centered.contains("paint_table_galley("));
    }
}


#[cfg(test)]
mod shared_table_rendered_geometry_tests{
    use crate::theme;
    use eframe::egui::{self,Align,Layout,Rect,Vec2};
    use crate::ui_test_support::{test_context,TRACE,assert_geometry_value,assert_rect_geometry,assert_rect_inside};
    #[test]
    fn checked_row_orange_overrides_blue_hover_without_moving_cells(){
        fn contains_paint(shape:&egui::Shape,rect:Rect,fill:egui::Color32)->bool{
            match shape{
                egui::Shape::Rect(s)=>s.fill==fill&&(s.rect.min-rect.min).length()<=1.5&&(s.rect.max-rect.max).length()<=1.5,
                egui::Shape::Vec(shapes)=>shapes.iter().any(|s|contains_paint(s,rect,fill)),
                _=>false,
            }
        }
        let ctx=test_context();
        let screen=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(800.0,500.0));
        let mut baseline=None;
        for (checked,hover) in [(false,false),(false,true),(true,true),(true,false)]{
            let mut measured=None;
            for frame in 0..3{
                let events=if hover{vec![egui::Event::PointerMoved(egui::pos2(100.0,28.0))]}
                    else{vec![egui::Event::PointerGone]};
                let output=ctx.run(egui::RawInput{screen_rect:Some(screen),events,..Default::default()},|ctx|{
                    egui::CentralPanel::default().show(ctx,|ui|{
                        let rect=Rect::from_min_size(egui::pos2(20.0,12.0),Vec2::new(308.0,42.0));
                        crate::table::fixed_row(ui,"selection-paint",rect,0,&[44.0,256.0],8.0,
                            crate::table::RowTone::SelectedIf(checked),|_,cells|measured=Some((rect,cells)));
                    });
                });
                let (rect,cells)=measured.unwrap();
                let fill=if checked{theme::selected_palette().fill}else if hover{theme::hover_palette().row_fill}else{theme::management_table_row_fill(0)};
                if let Some(old)=baseline{assert_eq!(cells,old);}else{baseline=Some(cells);}
                // egui hover may settle after the first frame; check settled output below.
                if frame == 2 {assert!(output.shapes.iter().any(|s|contains_paint(&s.shape,rect,fill)));}
            }
        }
    }
    #[test]
    fn reserved_registry_chrome_keeps_real_rows_and_rail_separate(){
        // Actual table paint, not a second mock grid. The zero/short cases
        // reserve ten rows without filling their unused space.
        fn collect(shape:&egui::Shape,out:&mut Vec<(Rect,egui::Color32)>){
            match shape{
                egui::Shape::Rect(r) if r.stroke.width==0.0&&r.fill.a()>0=>out.push((r.rect,r.fill)),
                egui::Shape::Vec(shapes)=>for shape in shapes{collect(shape,out);},
                _=>{}
            }
        }
        for scale in [1.0,1.25,1.5,2.0]{
            for width in [640.0,280.0]{
                for count in [0,1,2,9,10,11,100]{
                    let ctx=test_context();ctx.set_pixels_per_point(scale);
                    let screen=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(1000.0,800.0));
                    for frame_index in 0..3{
                        let mut viewport=Rect::NOTHING;
                        let mut rows=Vec::new();
                        TRACE.with(|trace|*trace.borrow_mut()=Some(Vec::new()));
                        let output=ctx.run(egui::RawInput{screen_rect:Some(screen),
                            events:vec![egui::Event::PointerMoved(egui::pos2(60.0,70.0))],
                            ..Default::default()},|ctx|{
                            egui::CentralPanel::default().show(ctx,|ui|{
                                ui.allocate_ui_with_layout(Vec2::new(width,600.0),Layout::top_down(Align::Min),|slot|{
                                    slot.set_width(width);slot.set_max_width(width);
                                    viewport=crate::table::registry_table_reserved_rows(slot,"reserved-chrome",
                                        ["name","action"],[240.0,100.0],10,count,None,
                                        |_|crate::table::RowTone::Alternating,
                                        |_,_,index,rect|rows.push((index,rect)));
                                });
                            });
                        });
                        let trace=TRACE.with(|trace|trace.borrow_mut().take()).unwrap();
                        if frame_index<2{continue;}
                        let get=|role|trace.iter().find(|(name,_)|*name==role).unwrap().1;
                        let header=get("table header");let frame=get("table perimeter");
                        let separator=get("table scrollbar separator");
                        assert_geometry_value("reserved table","rail boundary",separator.center().x,header.right()-10.0,0.5);
                        assert!(separator.bottom()<=frame.bottom()+0.5);
                        for (_,segment) in trace.iter().filter(|(name,_)|*name=="table rail separator paint"){
                            assert!(segment.bottom()<=header.bottom()-theme::MANAGEMENT_TABLE_HEADER_OUTLINE_HEIGHT+0.5||
                                segment.top()>=header.bottom()-0.5);
                        }
                        let mut painted=Vec::new();for s in &output.shapes{
                            let mut local=Vec::new();collect(&s.shape,&mut local);
                            for (rect,color) in &local{
                                if *color==egui::Color32::from_rgb(59,57,65){
                                    let visible=rect.intersect(s.clip_rect);
                                    assert!(!visible.is_positive()||frame.shrink(theme::FRAME_STROKE_WIDTH).expand(0.05).contains_rect(visible),
                                        "grid rule overlaps the perimeter: {visible:?} vs {frame:?}");
                                }
                                if (*color==egui::Color32::from_rgb(25,25,27)||*color==egui::Color32::from_rgb(30,30,32))&&
                                    rows.iter().any(|(_,row)|(row.min-rect.min).length()<=0.5&&(row.max-rect.max).length()<=0.5){
                                    let visible=rect.intersect(s.clip_rect);
                                    assert!(!visible.is_positive()||viewport.expand(0.5).contains_rect(visible),
                                        "actual stripe paint escapes the native viewport: {visible:?} vs {viewport:?}");
                                }
                            }
                            painted.extend(local);
                        }
                        if width==640.0{
                            assert_geometry_value("reserved table","viewport height",viewport.height(),420.0,0.5);
                            let bottom=header.bottom()+count.min(10) as f32*theme::MANAGEMENT_COMPACT_ROW_HEIGHT;
                            assert_geometry_value("reserved table","real frame bottom",frame.bottom(),bottom,0.5);
                            if count<=10{
                                assert_eq!(rows.len(),count);
                                for &(index,row) in &rows{
                                    let expected=if index%2==0{egui::Color32::from_rgb(25,25,27)}
                                        else{egui::Color32::from_rgb(30,30,32)};
                                    assert!(painted.iter().any(|(r,c)|*c==expected&&
                                        (r.min-row.min).length()<=0.5&&(r.max-row.max).length()<=0.5),
                                        "real row must retain its stripe even under the pointer");
                                    let rule=Rect::from_min_max(egui::pos2(row.left(),row.bottom()-theme::SOFT_DIVIDER_WIDTH),row.max)
                                        .intersect(frame.shrink(theme::FRAME_STROKE_WIDTH));
                                    let hits=painted.iter().filter(|(r,c)|*c==egui::Color32::from_rgb(59,57,65)&&
                                        (r.min-rule.min).length()<=0.5&&(r.max-rule.max).length()<=0.5).count();
                                    assert_eq!(hits,usize::from(index+1<count),"final row boundary belongs to the perimeter");
                                }
                            }
                        }
                        assert!(rows.iter().all(|(index,_)|*index<count));
                        assert!(!painted.iter().any(|(r,c)|*c==theme::hover_palette().row_fill&&
                            rows.iter().any(|(_,row)|(r.min-row.min).length()<=0.5&&(r.max-row.max).length()<=0.5)),
                            "a cell/action list must not show whole-row hover");
                    }
                }
            }
        }
    }
    #[test]
    fn bounded_registry_reserves_ten_rows_or_safe_height_and_reveals_last_row(){
        for width in [640.0,280.0]{
            for budget in [600.0,220.0]{
                for count in [0usize,1,10,11,100]{
                    let ctx=test_context();
                    let screen=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(1000.0,800.0));
                    for frame in 0..3{
                        let mut viewport=Rect::NOTHING;
                        let mut rows=Vec::new();
                        let mut allocated=0.0;
                        let _=ctx.run(egui::RawInput{screen_rect:Some(screen),time:Some(frame as f64*0.2),..Default::default()},|ctx|{
                            egui::CentralPanel::default().show(ctx,|ui|{
                                ui.allocate_ui_with_layout(Vec2::new(width,budget),Layout::top_down(Align::Min),|slot|{
                                    slot.set_width(width);slot.set_max_width(width);
                                    let top=slot.cursor().top();
                                    viewport=crate::table::registry_table_reserved_rows_with_budget(slot,"bounded-registry",
                                        ["name","action"],[240.0,100.0],10,Some(budget),count,
                                        count.checked_sub(1),|_|crate::table::RowTone::Alternating,
                                        |_,_,index,rect|rows.push((index,rect)));
                                    allocated=slot.cursor().top()-top-slot.spacing().item_spacing.y;
                                });
                            });
                        });
                        let rail=if width==280.0{crate::scrollbar::management_table_scroll_style().allocated_width()}else{0.0};
                        let chrome=theme::MANAGEMENT_TABLE_HEADER_HEIGHT+rail;
                        let expected=(10.0*theme::MANAGEMENT_COMPACT_ROW_HEIGHT).min((budget-chrome).floor());
                        assert!((viewport.height()-expected).abs()<=1.0,"{width}/{budget}/{count}: {viewport:?}");
                        assert!((allocated-(chrome+expected)).abs()<=1.0,"fixed footprint {allocated}");
                        assert!(allocated<=budget+0.5);
                        assert!(rows.iter().all(|(index,_)|*index<count));
                        if frame==2&&count>0{
                            assert!(rows.iter().any(|(index,rect)|*index==count-1&&rect.intersects(viewport)),
                                "last real row must be reachable");
                        }
                    }
                }
            }
        }
    }
    #[test]
    fn reserved_registry_native_wheel_and_handle_drag_keep_grid_inside_frame(){
        fn inspect(shape:&egui::Shape,clip:Rect,rail:Rect,interior:Rect,handles:&mut Vec<Rect>){
            match shape{
                egui::Shape::Vec(shapes)=>for shape in shapes{inspect(shape,clip,rail,interior,handles);},
                egui::Shape::Rect(shape)=>{
                    let visible=shape.rect.intersect(clip);
                    if !visible.is_positive(){return;}
                    if shape.fill==egui::Color32::from_rgb(59,57,65){
                        // Actual emitted grid paint, not only logical trace positions.
                        assert!(interior.expand(0.5).contains_rect(visible),"scrolled grid escaped frame");
                    }
                    if shape.fill.a()>0&&rail.expand(1.0).contains_rect(visible)&&
                        visible.width()>=4.0&&visible.width()<=12.0&&
                        visible.height()>=20.0&&visible.height()<rail.height()-2.0{
                        handles.push(visible);
                    }
                },
                _=>{}
            }
        }
        for scale in [1.0,1.25,1.5,2.0]{
            for width in [640.0,280.0]{
                let ctx=test_context();ctx.set_pixels_per_point(scale);
                let screen=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(1000.0,800.0));
                let draw=|events:Vec<egui::Event>|{
                    let mut viewport=Rect::NOTHING;
                    let mut rows=Vec::new();
                    TRACE.with(|trace|*trace.borrow_mut()=Some(Vec::new()));
                    let output=ctx.run(egui::RawInput{screen_rect:Some(screen),events,..Default::default()},|ctx|{
                        egui::CentralPanel::default().show(ctx,|ui|{
                            ui.allocate_ui_with_layout(Vec2::new(width,600.0),Layout::top_down(Align::Min),|slot|{
                                slot.set_width(width);slot.set_max_width(width);
                                viewport=crate::table::registry_table_reserved_rows(slot,"native-grid-drag",
                                    ["name","action"],[240.0,100.0],10,100,None,
                                    |_|crate::table::RowTone::Alternating,|_,_,index,rect|rows.push((index,rect)));
                            });
                        });
                    });
                    let trace=TRACE.with(|trace|trace.borrow_mut().take()).unwrap();
                    let frame=trace.iter().find(|(name,_)|*name=="table perimeter").unwrap().1;
                    let first=rows.iter().filter(|(_,rect)|rect.intersect(viewport).height()>1.0)
                        .map(|(index,_)|*index).min().expect("visible real row");
                    let rail=Rect::from_min_max(egui::pos2(viewport.right(),viewport.top()),
                        egui::pos2(frame.right(),viewport.bottom()));
                    let mut handles=Vec::new();
                    for shape in &output.shapes{inspect(&shape.shape,shape.clip_rect,rail,frame.shrink(theme::FRAME_STROKE_WIDTH),&mut handles);}
                    (first,viewport,rail,handles)
                };
                for _ in 0..3{let _=draw(vec![]);}
                let (initial,viewport,_,_)=draw(vec![]);
                let pointer=viewport.center();
                for _ in 0..3{let _=draw(vec![egui::Event::PointerMoved(pointer),egui::Event::MouseWheel{
                    unit:egui::MouseWheelUnit::Point,delta:egui::vec2(0.0,-720.0),modifiers:egui::Modifiers::NONE}]);}
                for _ in 0..20{let _=draw(vec![]);}
                let (scrolled,_,rail,handles)=draw(vec![]);
                assert!(scrolled>initial,"native wheel did not advance visible rows");
                assert_geometry_value("registry native rail","width",rail.width(),10.0,0.5);
                let handle=handles.into_iter().min_by(|a,b|a.height().total_cmp(&b.height()))
                    .expect("native painted scrollbar handle");
                let start=handle.center();
                let target=egui::pos2(start.x,rail.top()+handle.height()*0.5+2.0);
                assert!(target.y<start.y-1.0,"wheel must move the actual handle before drag");
                let _=draw(vec![egui::Event::PointerMoved(start)]);
                let _=draw(vec![egui::Event::PointerButton{pos:start,button:egui::PointerButton::Primary,pressed:true,modifiers:egui::Modifiers::NONE}]);
                let _=draw(vec![egui::Event::PointerMoved(target)]);
                let _=draw(vec![egui::Event::PointerButton{pos:target,button:egui::PointerButton::Primary,pressed:false,modifiers:egui::Modifiers::NONE}]);
                for _ in 0..8{let _=draw(vec![]);}
                let (dragged,_,_,_)=draw(vec![]);
                assert!(dragged<scrolled,"dragging actual native handle did not move visible rows back");
            }
        }
    }
    #[test]
    fn row_scope_clips_every_body_and_interactive_rows_paint_once(){
        fn count_fill(shape:&egui::Shape,rect:Rect,colors:&[egui::Color32])->usize{
            match shape{
                egui::Shape::Rect(r) if colors.contains(&r.fill)&&
                    (r.rect.min-rect.min).length()<=0.5&&(r.rect.max-rect.max).length()<=0.5=>1,
                egui::Shape::Vec(shapes)=>shapes.iter().map(|s|count_fill(s,rect,colors)).sum(),
                _=>0,
            }
        }
        let ctx=test_context();
        let screen=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(800.0,500.0));
        let rect=Rect::from_min_size(egui::pos2(40.0,40.0),Vec2::new(308.0,42.0));
        let colors=[egui::Color32::from_rgb(25,25,27),theme::hover_palette().row_fill];
        for scale in [1.0,1.25,1.5,2.0]{
            ctx.set_pixels_per_point(scale);
            for enabled in [false,true]{
                for frame in 0..3{
                    let output=ctx.run(egui::RawInput{screen_rect:Some(screen),
                        events:vec![egui::Event::PointerMoved(rect.center())],..Default::default()},|ctx|{
                        egui::CentralPanel::default().show(ctx,|ui|{
                            crate::table::fixed_row(ui,"single-row-paint",rect,0,&[44.0,256.0],8.0,
                                crate::table::RowTone::Interactive(enabled),|row,_|{
                                    assert!(rect.expand(0.5).contains_rect(row.clip_rect()));
                                });
                        });
                    });
                    if frame==2{
                        assert_eq!(output.shapes.iter().map(|s|count_fill(&s.shape,rect,&colors)).sum::<usize>(),1);
                        let expected=[if enabled{colors[1]}else{colors[0]}];
                        assert_eq!(output.shapes.iter().map(|s|count_fill(&s.shape,rect,&expected)).sum::<usize>(),1);
                    }
                }
            }
        }
    }
    #[test]
    fn registry_action_minimum_preserves_data_columns(){
        let ctx=test_context();
        for scale in [1.0_f32,1.25,1.5,1.75,2.0]{
            ctx.set_pixels_per_point(scale);
            let _=ctx.run(egui::RawInput{screen_rect:Some(Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(1200.0,400.0))),..Default::default()},|ctx|{
                egui::CentralPanel::default().show(ctx,|ui|{
                    let width=crate::button::registry_action_width(ui,"긴 필수 버튼",theme::ButtonRole::Standard,56.0);
                    let columns=crate::table::RegistryColumns::balanced_text([220.0,190.0,140.0,200.0],3)
                        .with_registry_action_minimum(width,3);
                    let required=(3.0*width+2.0*theme::SPACE_8+2.0*theme::SPACE_6).max(200.0);
                    let minimum=220.0+190.0+140.0+required+3.0*theme::SPACE_8;
                    for available in [minimum-1.0,minimum,minimum+120.0]{
                        let actual=columns.widths(available,theme::SPACE_8);
                        assert_geometry_value("registry","minimum",columns.minimum_width(theme::SPACE_8),minimum,0.25);
                        assert_geometry_value("registry","action width",actual[3],required,0.25);
                        assert!(actual[0]>=220.0&&actual[1]>=190.0&&actual[2]>=140.0);
                    }
                });
            });
        }
    }

    #[test]
    fn registry_selection_keeps_visible_sides_and_only_caps_the_run(){
        fn collect(shape:&egui::Shape,clip:Rect,ink:egui::Color32,rects:&mut Vec<Rect>){
            match shape{
                egui::Shape::Vec(parts)=>for part in parts{collect(part,clip,ink,rects);},
                egui::Shape::Rect(part) if part.fill==ink=>{
                    let visible=part.rect.intersect(clip);
                    if visible.is_positive(){rects.push(visible);}
                }
                _=>{}
            }
        }
        for scale in [1.0,1.25,1.5]{
            let ctx=test_context();
            ctx.set_pixels_per_point(scale);
            let mut rows=Vec::new();
            TRACE.with(|trace|*trace.borrow_mut()=Some(Vec::new()));
            let output=ctx.run(egui::RawInput{
                screen_rect:Some(Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(960.0,640.0))),
                ..Default::default()
            },|ctx|{
                egui::CentralPanel::default().show(ctx,|ui|{
                    rows.clear();
                    crate::table::registry_table(ui,"selection-run-geometry",["Use","Location"],
                        [60.0,120.0],205.0,4,|i|i!=2,|_,_,_,rect|rows.push(rect));
                });
            });
            let trace=TRACE.with(|trace|trace.borrow_mut().take()).unwrap();
            let frame=trace.iter().rev().find(|(label,_)|*label=="table perimeter").unwrap().1;
            let mut edges=Vec::new();
            for shape in &output.shapes{collect(&shape.shape,shape.clip_rect,theme::selected_palette().border,&mut edges);}
            assert_eq!(rows.len(),4);
            let has=|x,y|edges.iter().any(|rect|rect.contains(egui::pos2(x,y)));
            let x=rows[0].center().x;
            assert!(has(x,rows[0].top()+0.5),"first cap ({scale}): {edges:?}");
            assert!(!has(x,rows[0].bottom()-0.5)&&!has(x,rows[1].top()+0.5),
                "an adjacent selected seam acquired an orange edge ({scale})");
            assert!(has(x,rows[1].bottom()-0.5),"last cap of the run ({scale})");
            assert!(!has(x,rows[2].center().y),"unselected row ({scale})");
            assert!(has(x,rows[3].top()+0.5)&&has(x,rows[3].bottom()-0.5),"isolated row ({scale})");
            for i in [0,1,3]{
                let y=rows[i].center().y;
                assert!(!has(frame.left()+0.25,y),"selection covered native frame ({scale})");
                assert!(has(frame.left()+theme::FRAME_STROKE_WIDTH+0.5,y),
                    "left selection clipped ({scale}): frame {frame:?}, rows {rows:?}, edges {edges:?}");
                assert!(edges.iter().any(|edge|edge.left()>x&&edge.contains(egui::pos2(edge.center().x,y))),
                    "right selection clipped ({scale}): frame {frame:?}, rows {rows:?}, edges {edges:?}");
            }
        }
    }
    #[test]
    fn registry_rows_keep_cell_edges_and_clipping_inside_the_painted_table(){
        let ctx=test_context();
        for width in [640.0,440.0,640.0]{
            let mut baseline:Option<Rect>=None;
            for (count,selected) in [(1,false),(30,false),(30,true),(1,true)]{
                let mut measured=Rect::NOTHING;
                let mut rows=Vec::new();
                TRACE.with(|trace|*trace.borrow_mut()=Some(Vec::new()));
                let output=ctx.run(egui::RawInput{
                    screen_rect:Some(Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(900.0,700.0))),
                    ..Default::default()
                },|ctx|{
                    egui::CentralPanel::default().show(ctx,|ui|{
                        ui.allocate_ui_with_layout(Vec2::new(width,300.0),Layout::top_down(Align::Min),|slot|{
                            slot.set_width(width);
                            slot.set_max_width(width);
                            measured=crate::table::registry_table(slot,"geometry-registry",["상품","수량"],
                                [200.0,90.0],180.0,count,|i|selected&&i==0,
                                |row,cells,index,rect|{
                                    rows.push((index,rect,cells,row.clip_rect()));
                                    row.painter().rect_filled(cells[0].shrink(3.0),0.0,
                                        egui::Color32::from_rgb(73,147,211));
                                });
                        });
                    });
                });
                let trace=TRACE.with(|trace|trace.borrow_mut().take()).expect("table trace");
                let frame=trace.iter().rev().find(|(name,_)|*name=="table perimeter")
                    .expect("table perimeter").1;
                assert!(frame.is_positive()&&measured.is_positive()&&!rows.is_empty());
                assert_geometry_value("table","viewport bottom",measured.bottom(),frame.bottom(),1.0);
                assert!(measured.right()<=frame.right()+1.0);
                if let Some(old)=baseline{assert_rect_geometry("table row count/selection",frame,old,1.0);}
                else{baseline=Some(frame);}
                for (_,rect,cells,clip) in &rows{
                    assert_geometry_value("table row","height",rect.height(),theme::MANAGEMENT_COMPACT_ROW_HEIGHT,1.0);
                    assert_rect_inside("first cell",cells[0],*rect,1.0);
                    assert_rect_inside("second cell",cells[1],*rect,1.0);
                    assert_geometry_value("table cells","gap",cells[1].left()-cells[0].right(),theme::SPACE_8,1.0);
                    if clip.is_positive(){assert_rect_inside("row paint clip",*clip,*rect,1.0);}
                }
                for pair in rows.windows(2){
                    assert_geometry_value("table rows","row spacing",pair[1].1.top()-pair[0].1.bottom(),0.0,1.0);
                }
                assert!(output.shapes.iter().any(|shape|matches!(&shape.shape,egui::Shape::Rect(r)
                    if r.stroke.color==theme::border_ink(theme::BorderRole::Standard) && r.stroke.width>0.0
                    && (r.rect.min-frame.min).length()<=1.5
                    && (r.rect.max-frame.max).length()<=1.5)),
                    "missing painted table perimeter: {frame:?}");
            }
        }
    }
}

#[cfg(test)]
mod owned_caption_tooltip_tests{
    use crate::typography;
    use eframe::egui::{self,Rect,Vec2,Sense};
    #[test]
    fn actual_form_and_table_captions_are_visible_with_explicit_overflow_policy(){
        for scale in [1.0_f32,1.25,1.5]{
            let ctx=crate::ui_test_support::test_context();
            ctx.set_pixels_per_point(scale);
            let screen=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(800.0,500.0));
            let mut field=Rect::NOTHING;
            let mut table=Rect::NOTHING;
            let mut narrow=Rect::NOTHING;
            let full="반도스탠드 대형 오케스트라 보면대";
            let output=ctx.run(egui::RawInput{screen_rect:Some(screen),..Default::default()},|ctx|{
                egui::CentralPanel::default().show(ctx,|ui|{
                    field=crate::ui_primitives::form_field_label_sized(ui,"판매 상태",180.0).rect;
                    table=ui.allocate_exact_size(Vec2::new(160.0,36.0),Sense::hover()).0;
                    crate::table::paint_management_text_cell(ui,table,"판매중","판매중",
                        typography::ManagementTableCellRole::Status,egui::Align2::LEFT_CENTER,
                        "caption-status",false);
                    narrow=ui.allocate_exact_size(Vec2::new(60.0,36.0),Sense::hover()).0;
                    crate::table::paint_management_text_cell(ui,narrow,full,full,
                        typography::ManagementTableCellRole::ProductName,egui::Align2::LEFT_CENTER,
                        "caption-long-product",false);
                });
            });
            crate::ui_test_support::assert_painted_caption(&output,"판매 상태",field);
            crate::ui_test_support::assert_painted_caption(&output,"판매중",table);
            let ink=crate::ui_test_support::assert_caption_visibility(&output,full,narrow,true);
            assert!(ink.width()>narrow.width(),"long product fixture must actually overflow");
        }
    }

}
