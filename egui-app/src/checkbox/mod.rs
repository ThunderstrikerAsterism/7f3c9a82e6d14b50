//! Shared checkbox rendering and fixed list/table placement; callers own selection.
use crate::ui_layout::geometry::SharedUiClipExt as _;
use crate::ui_layout::geometry::SharedAllocationExt as _;
use crate::ui_layout::geometry::{AlignedUiBuilderExt as _,CardWidthPolicy,UiWidthPolicyExt as _};
use eframe::egui::{self,Align,Layout,Rect,Response,Ui,Vec2};
use crate::theme;
/**
 * Shared management-table checkbox placement.
 *
 * `cell` is the complete first-column rectangle (44pt Freight, 48pt Excel,
 * or another approved width). `vertical_area` is the 42pt data-row rect,
 * or the fixed header's text area excluding its inner 2pt bottom outline.
 * The checkbox always follows Freight Assignment's centered 36pt/34pt
 * hit-box policy rather than a caller-specific `shrink2` or `Ui::put`.
 */
fn management_table_checkbox_rect(
    cell:Rect,vertical_area:Rect,icon_width:f32,icon_spacing:f32
)->Rect{
    debug_assert!(icon_width>=0.0&&icon_spacing>=0.0);
    egui::Rect::from_center_size(
        egui::pos2(cell.center().x,vertical_area.center().y),
        egui::vec2(
            icon_width+icon_spacing,
            vertical_area.height().min(theme::INPUT_HEIGHT)
        )
    )
}

/// Render either a fixed-header select-all checkbox or a body-row checkbox
/// with identical centering, clipping, stable identity and enabled semantics.
/// Keep selection business rules at the call site.
pub(crate) fn management_table_checkbox(
    ui:&mut Ui,cell:Rect,vertical_area:Rect,
    checked:&mut bool,enabled:bool,id:impl std::hash::Hash
)->Response {
    let rect=management_table_checkbox_rect(
        cell,vertical_area,ui.spacing().icon_width,ui.spacing().icon_spacing
    );
    let rect=crate::ui_layout::geometry::aligned_rect(rect);
    let clip=cell.intersect(vertical_area).intersect(ui.clip_rect());
    let mut builder=egui::UiBuilder::new()
        .id_salt(id)
        .aligned_max_rect(rect)
        .layout(egui::Layout::left_to_right(egui::Align::Center));
    if !enabled {
        builder=builder.disabled();
    }
    ui.scope_builder(builder,|control|{
        control.restrict_shared_clip(clip);
        checkbox(control,checked,"",true)
    }).inner
}

/// Shared checkbox control. The caller owns the checked state and its
/// business transition; enabled state, widget construction and future visual
/// policy are centralized here.
pub(crate) fn checkbox(
    ui:&mut Ui,checked:&mut bool,label:&str,enabled:bool
)->Response{
    // Scope native widget visuals to this control. Keep native hit testing,
    // keyboard handling, text layout and disabled-state dimming unchanged.
    let original_style=ui.style().clone();
    if *checked&&enabled&&ui.is_enabled(){
        crate::highlight::checked_checkbox(ui);
    }
    let response=ui.add_enabled(enabled,egui::Checkbox::new(checked,crate::typography::form_control_label(label)));
    ui.set_style(original_style);
    if response.changed(){ui.ctx().request_repaint();}
    #[cfg(test)]
    crate::ui_test_support::record_control_response("checkbox",&response,ui.clip_rect(),None);
    crate::floating_notice::remember_response(ui.ctx(),&response);
    response
}

// Single density owner for compact native rendering and form reservation.
const COMPACT_CHOICE_ROW_HEIGHT:f32=theme::SPACE_24;
const COMPACT_CHOICE_ROW_GAP:f32=theme::SPACE_4;

/// Compact form choices are one semantic group, not separate 36pt inputs.
/// Only the child inherits this density. Native checkbox painting, IDs and
/// permissions remain owned by checkbox(); table and single-field roles
/// keep their existing dimensions.
fn compact_group<R>(ui:&mut Ui,render:impl FnOnce(&mut Ui)->R)->R{
    ui.with_layout(Layout::top_down(Align::Min),|group|{
        group.spacing_mut().interact_size.y=COMPACT_CHOICE_ROW_HEIGHT;
        group.spacing_mut().item_spacing.y=COMPACT_CHOICE_ROW_GAP;
        render(group)
    }).inner
}

// Plain short-caption form choices have a compact footprint. Do not reuse
// this policy for full-width list rows or checkbox/quantity composites.
const COMPACT_CHOICE_COLUMN_MIN_WIDTH:f32=112.0;
const COMPACT_CHOICE_COLUMN_GAP:f32=theme::SPACE_8;

/// Width of the native single-line checkbox used by responsive option groups.
pub(crate) fn checkbox_inline_width(ui:&Ui,label:&str)->f32{
    let spacing=ui.spacing();
    let text=egui::WidgetText::from(crate::typography::form_control_label(label)).into_galley_impl(ui.ctx(),ui.style(),
        egui::text::TextWrapping::no_max_width(),egui::FontSelection::default(),Align::Min);
    (text.size().x+spacing.icon_width+spacing.icon_spacing).max(spacing.interact_size.y).ceil()
}

// Match egui 0.33 native checkbox typography (default font) and keep the
// approved conservative column footprint. Multi-line choices use one column.
fn compact_choice_column_metrics(ctx:&egui::Context,style:&egui::Style,labels:&[&str])->(f32,bool){
    let spacing=&style.spacing;
    let mut column=COMPACT_CHOICE_COLUMN_MIN_WIDTH;
    let mut single_line=spacing.icon_width<=COMPACT_CHOICE_ROW_HEIGHT;
    for label in labels{
        let galley=egui::WidgetText::from(crate::typography::form_control_label(label)).into_galley_impl(ctx,style,
            egui::text::TextWrapping::no_max_width(),egui::FontSelection::default(),Align::Min);
        column=column.max((galley.size().x+spacing.icon_width+spacing.icon_spacing
            +2.0*spacing.button_padding.x).max(spacing.interact_size.x).ceil());
        single_line&=galley.rows.len()<=1&&galley.size().y<=COMPACT_CHOICE_ROW_HEIGHT;
    }
    (column,single_line)
}

// Native Checkbox is an unframed AtomLayout: the icon and icon gap, not
// button padding, are subtracted from the actual available text width.
fn compact_choice_wrapped_row_height(ctx:&egui::Context,style:&egui::Style,width:f32,label:&str)->f32{
    let spacing=&style.spacing;
    let text_width=(width-spacing.icon_width-spacing.icon_spacing).max(0.0);
    let galley=egui::WidgetText::from(crate::typography::form_control_label(label)).into_galley_impl(ctx,style,
        egui::text::TextWrapping::from_wrap_mode_and_width(egui::TextWrapMode::Wrap,text_width),
        egui::FontSelection::default(),Align::Min);
    galley.size().y.max(COMPACT_CHOICE_ROW_HEIGHT).max(spacing.icon_width)
}

// Shared responsive placement; rendering does not need to calculate the
// wrapped height a second time because the native widgets allocate it.
fn compact_choice_placement(ctx:&egui::Context,style:&egui::Style,
    available:f32,labels:&[&str])->(usize,f32,bool){
    let (column,single_line)=compact_choice_column_metrics(ctx,style,labels);
    let columns=if single_line&&labels.len()>1&&crate::ui_layout::geometry::pair_fits(
        available,column,COMPACT_CHOICE_COLUMN_GAP){2}else{1};
    let width=if columns==2{2.0*column+COMPACT_CHOICE_COLUMN_GAP}else{column.min(available.max(0.0))};
    let needs_wrapped_height=columns==1&&(!single_line||width<column);
    (columns,width,needs_wrapped_height)
}

/// Return columns, occupied width and row height budget. Reservation and
/// rendering share the placement policy; only reservation measures height.
pub(crate) fn compact_choice_layout(ctx:&egui::Context,style:&egui::Style,
    available:f32,labels:&[&str])->(usize,f32,f32){
    if labels.is_empty(){return (1,0.0,0.0);}
    let (columns,width,needs_wrapped_height)=compact_choice_placement(ctx,style,available,labels);
    let rows=labels.len().div_ceil(columns);
    let base=rows as f32*COMPACT_CHOICE_ROW_HEIGHT+rows.saturating_sub(1) as f32*COMPACT_CHOICE_ROW_GAP;
    let height=if needs_wrapped_height{
        base+labels.iter().map(|label|compact_choice_wrapped_row_height(ctx,style,width,label)
            -COMPACT_CHOICE_ROW_HEIGHT).sum::<f32>()
    }else{base};
    (columns,width,height)
}

/// Two compact, left-aligned columns instead of dividing the whole value
/// area. All selection storage remains in the caller's original order.
/// Supply a distinct stable group salt. Indices identify fixed-order choices;
/// dynamic/reordered domain lists use checkbox_list_row with domain keys.
pub(crate) fn compact_choice_group(ui:&mut Ui,id:impl std::hash::Hash,selected:&mut [bool],labels:&[&str],enabled:bool){
    assert_eq!(selected.len(),labels.len());
    if labels.is_empty(){return;}
    let group_id=ui.make_persistent_id(("compact-choice-group",id));
    let (columns,width,_)=compact_choice_placement(ui.ctx(),ui.style(),ui.available_width(),labels);
    compact_group(ui,|group|{
        group.apply_shared_width(CardWidthPolicy::Fixed,width);
        group.spacing_mut().item_spacing.x=COMPACT_CHOICE_COLUMN_GAP;
        group.style_mut().wrap_mode=Some(egui::TextWrapMode::Wrap);
        let draw=|pane:&mut Ui,selected:&mut [bool],start:usize,step:usize|{
            for index in (start..labels.len()).step_by(step){
                // Global child identity excludes the responsive column parent
                // and its transient auto-ID salt. Native checkbox owns focus.
                pane.scope_builder(egui::UiBuilder::new().id(group_id.with(index)),
                    |cell|checkbox(cell,&mut selected[index],labels[index],enabled));
            }
        };
        if columns==2{
            group.columns(2,|cols|{
                draw(&mut cols[0],selected,0,2);
                draw(&mut cols[1],selected,1,2);
            });
        }else{
            draw(group,selected,0,1);
        }
    });
}

/// One full-width, fixed-height checkbox-list row with stable identity.
/// The row layout is shared while the caller retains domain-specific updates.
pub(crate) fn checkbox_list_row(
    ui:&mut Ui,id:impl std::hash::Hash,
    checked:&mut bool,label:&str,enabled:bool,height:f32
)->Response{
    let row_id=ui.make_persistent_id(("checkbox-list-row",id));
    ui.shared_allocate_ui_with_layout(
        Vec2::new(ui.available_width(),height),
        Layout::left_to_right(Align::Center),
        |row|{
            row.scope_builder(egui::UiBuilder::new().id(row_id),|cell|{
                checkbox(cell,checked,label,enabled)
            }).inner
        }
    ).inner
}


#[cfg(test)]
mod regression_tests;

#[cfg(test)]
mod private_api_contract_table_checkbox_is_centered_for_freight_and_excel_column_widths {
    use super::*;

    #[test]
    fn table_checkbox_is_centered_for_freight_and_excel_column_widths(){
        // The 44pt and 48pt first columns differ in width but NOT their
        // widget-centering rule; no 8pt/4pt shrink offsets are permitted.
        for width in [44.0,48.0] {
            let cell=Rect::from_min_size(
                egui::pos2(100.0,200.0),Vec2::new(width,42.0)
            );
            let rect=management_table_checkbox_rect(cell,cell,18.0,4.0);
            assert_eq!(rect.center(),cell.center());
            assert_eq!(rect.height(),theme::INPUT_HEIGHT);
            assert_eq!(rect.width(),22.0);
            assert_eq!(rect.left()-cell.left(),cell.right()-rect.right());
            assert_eq!(rect.top()-cell.top(),cell.bottom()-rect.bottom());
            assert!(cell.contains(rect.min)&&cell.contains(rect.max));
        }
    }

    #[test]
    fn table_header_checkbox_is_centered_above_inner_two_point_rule(){
        let first_col=Rect::from_min_size(
            egui::pos2(100.0,300.0),Vec2::new(48.0,36.0)
        );
        let text_area=Rect::from_min_max(
            egui::pos2(0.0,300.0),
            egui::pos2(600.0,336.0-theme::MANAGEMENT_TABLE_HEADER_OUTLINE_HEIGHT)
        );
        let rect=management_table_checkbox_rect(first_col,text_area,18.0,4.0);
        assert_eq!(rect.center().x,first_col.center().x);
        assert_eq!(rect.center().y,text_area.center().y);
        assert_eq!(rect.height(),34.0);
        assert_eq!(rect.bottom(),text_area.bottom());
        assert_eq!(rect.left()-first_col.left(),first_col.right()-rect.right());
        assert!(rect.bottom()<=first_col.bottom()-theme::MANAGEMENT_TABLE_HEADER_OUTLINE_HEIGHT);
    }
}
