//! Shared table renderer: surface, header, row/viewport geometry and sort hit testing.
//! Screens retain column data, stable IDs and business sort state.
use crate::ui_layout::geometry::SharedUiClipExt as _;
use crate::ui_layout::geometry::SharedPainterClipExt as _;
use crate::ui_layout::geometry::SharedAllocationExt as _;
use crate::ui_layout::geometry::AlignedUiBuilderExt as _;
use eframe::egui::{self,Color32,Rect,Stroke,Ui,Vec2};
use crate::ui_layout::geometry::UiWidthPolicyExt;
use crate::{theme,typography};
use eframe::egui::{Sense,Align};
use crate::ui_primitives::{overflow_region_tooltip,text_exceeds_rect,positioned_text_overflow};

const MANAGEMENT_TABLE_ACTION_INSET:f32=theme::SPACE_6;
const MANAGEMENT_CLIENT_NAME_COLUMN_WIDTH:f32 = 172.0;
const MANAGEMENT_CLIENT_PHONE_COLUMN_WIDTH:f32 = 154.0;
const MANAGEMENT_CLIENT_TERMS_COLUMN_WIDTH:f32 = 350.0;
const RECEPTION_ITEMS_HEADER_HEIGHT: f32 = 32.0;

/// Shared editable-cell text placement, clipping and overflow measurement.
fn paint_editable_cell_text(
    ui:&Ui,clip:Rect,label:&str,full:&str,font:egui::FontId,ink:Color32,
    right:bool,y_adjust:Option<f32>
)->bool{
    let galley=ui.painter().layout_no_wrap(label.to_owned(),font,ink);
    let overflow=label!=full || text_exceeds_rect(galley.size(),clip.intersect(ui.clip_rect()));
    let mut origin=reception_item_value_origin(clip,galley.size(),right);
    origin.y=match y_adjust{
        Some(offset)=>origin.y+offset,
        None if galley.mesh_bounds.is_positive()=>clip.center().y-galley.mesh_bounds.center().y,
        None=>origin.y,
    };
    ui.painter().with_shared_clip(clip).galley(origin,galley,ink);
    overflow
}

/// Shared fixed-cell interaction and semantic cursor.
pub(crate) fn editable_cell_hit(
    ui:&Ui,rect:Rect,id:egui::Id,editable:bool,cursor:egui::CursorIcon,
    overflow:bool,full:&str
)->egui::Response{
    let response=ui.interact(rect,id,if editable{Sense::click()}else{Sense::hover()});
    #[cfg(test)]
    crate::ui_test_support::record_highlight_target("editable table cell",response.rect,ui.clip_rect());
    #[cfg(test)]
    crate::ui_test_support::record_control_response("editable table cell",&response,ui.clip_rect(),None);
    let response=crate::ui_primitives::overflow_tooltip(response,overflow,full);
    if editable{response.on_hover_cursor(cursor)}else{response}
}

/// Registry row selection uses one actual hit rectangle and the table's
/// existing hover/selected surface; no extra geometry or layout allocation.
pub(crate) fn registry_row_hit(ui:&Ui,rect:Rect,id:egui::Id,enabled:bool)->egui::Response{
    let response=ui.interact(rect,id,if enabled{Sense::click()}else{Sense::hover()});
    #[cfg(test)]
    crate::ui_test_support::record_highlight_target("registry row",response.rect,ui.clip_rect());
    #[cfg(test)]
    crate::ui_test_support::record_control_response("registry row",&response,ui.clip_rect(),None);
    response
}

fn header_begin(ui:&Ui,header:Rect,content:Rect)->Rect{
    let text=Rect::from_min_max(content.min,egui::pos2(
        content.right(),content.bottom()-theme::MANAGEMENT_TABLE_HEADER_OUTLINE_HEIGHT
    ));
    ui.painter().with_shared_clip(header).rect_filled(header,0.0,theme::surface_palette(theme::SurfaceRole::TableHeader,theme::VisualState::Normal).fill);
    text
}

pub(crate) fn header_finish(ui:&Ui,header:Rect){
    ui.painter().with_shared_clip(header).rect_filled(
        Rect::from_min_max(egui::pos2(header.left(),
            header.bottom()-theme::MANAGEMENT_TABLE_HEADER_OUTLINE_HEIGHT),
            header.right_bottom()),0.0,theme::border_ink(theme::BorderRole::TableHeader));
}

fn outline_bounds(header:Rect,body:Rect)->Rect{
    Rect::from_min_max(header.min,
        egui::pos2(header.right(),body.bottom().max(header.bottom())))
}

fn finish(ui:&Ui,header:Rect,body:Rect){
    paint_frame(ui,outline_bounds(header,body));
}

fn paint_frame(ui:&Ui,bounds:Rect){
    paint_frame_with_painter(ui.painter(),bounds);
}

fn paint_frame_with_painter(painter:&egui::Painter,bounds:Rect){
    if bounds.width()>0.0 && bounds.height()>0.0{
        painter.with_shared_clip(bounds).rect_stroke(
            bounds,0.0,Stroke::new(theme::FRAME_STROKE_WIDTH,theme::border_ink(theme::BorderRole::Standard)),
            egui::StrokeKind::Inside);
    }
}

/// Native body allocation, captured immediately when egui finishes its scroll.
/// A short registry may paint less than it reserves.
#[derive(Clone,Copy,Debug)]
pub(crate) struct TableBody{
    inner_rect:Rect,
    outer_bottom:f32,
    paint_bottom:Option<f32>,
}
impl TableBody{
    fn measured(ui:&Ui,inner_rect:Rect)->Self{
        // egui 0.33.3 advances the parent cursor after its actual outer_rect.
        // Remove item spacing; do not predict a rail from column width.
        let outer_bottom=(ui.cursor().top()-ui.spacing().item_spacing.y).max(inner_rect.bottom());
        Self{inner_rect,outer_bottom,paint_bottom:None}
    }
    fn shorten(mut self,bottom:f32)->Self{
        self.paint_bottom=Some(bottom.min(self.inner_rect.bottom()));
        self
    }
    pub(crate) fn data_rect(self,layout:ManagementTableHeader)->Rect{
        Rect::from_min_max(self.inner_rect.min,egui::pos2(
            self.inner_rect.right().min(layout.header_content_rect.right()),
            self.inner_rect.bottom()))
    }
}
/// Retain native IDs, offsets, content extent and result unchanged.
pub(crate) struct TableScrollOutput<R>{
    native:egui::containers::scroll_area::ScrollAreaOutput<R>,
    pub(crate) geometry:TableBody,
}
impl<R> std::ops::Deref for TableScrollOutput<R>{
    type Target=egui::containers::scroll_area::ScrollAreaOutput<R>;
    fn deref(&self)->&Self::Target{&self.native}
}
impl<R> TableScrollOutput<R>{
    fn measured(ui:&Ui,native:egui::containers::scroll_area::ScrollAreaOutput<R>)->Self{
        let geometry=TableBody::measured(ui,native.inner_rect);
        Self{native,geometry}
    }
}

/// The measured native viewport is the single source of truth for the
/// frame and the fixed separator. The right gutter is never a data column.
#[derive(Clone,Copy,Debug)]
struct TableGeometry{
    frame:Rect,
    separator:Option<Rect>,
    header_bottom:f32,
}

impl TableGeometry{
    fn new(layout:ManagementTableHeader,body:TableBody)->Self{
        let header=layout.header_rect;
        let frame=outline_bounds(header,Rect::from_min_max(header.min,egui::pos2(header.right(),
            body.paint_bottom.unwrap_or(body.outer_bottom))));
        let data_bottom=body.paint_bottom.unwrap_or(body.inner_rect.bottom());
        let x=layout.header_content_rect.right();
        let half=theme::FRAME_STROKE_WIDTH*0.5;
        let separator=(layout.scrollbar_gutter>0.0&&x>frame.left()+half&&x<frame.right()-half)
            .then(||Rect::from_min_max(
                egui::pos2(x-half,header.top()+theme::FRAME_STROKE_WIDTH),
                egui::pos2(x+half,data_bottom.max(header.bottom()))
            ));
        Self{frame,separator,header_bottom:header.bottom()}
    }
    fn paint(self,ui:&Ui){
        if let Some(rect)=self.separator{
            let clip=self.frame.intersect(ui.clip_rect());
            paint_rail_separator(&ui.painter().with_shared_clip(clip),rect,self.frame,self.header_bottom);
            #[cfg(test)]
            crate::ui_test_support::record("table scrollbar separator",rect);
        }
        paint_frame(ui,self.frame);
        #[cfg(test)]
        crate::ui_test_support::record("table perimeter",self.frame);
        #[cfg(test)]
        crate::ui_test_support::record_component_geometry("table",self.frame,ui.clip_rect(),None);
    }
}

/// Both native and docked inline rails use the same disjoint edge paint.
fn paint_rail_separator(painter:&egui::Painter,rect:Rect,frame:Rect,header_bottom:f32){
    let segments=[
        Rect::from_min_max(rect.min,egui::pos2(rect.right(),
            rect.bottom().min(header_bottom-theme::MANAGEMENT_TABLE_HEADER_OUTLINE_HEIGHT))),
        Rect::from_min_max(egui::pos2(rect.left(),rect.top().max(header_bottom)),
            egui::pos2(rect.right(),rect.bottom().min(frame.bottom()-theme::FRAME_STROKE_WIDTH))),
    ];
    for segment in segments.into_iter().filter(|r|r.is_positive()){
        painter.rect_filled(segment,0.0,theme::border_ink(theme::BorderRole::Standard));
        #[cfg(test)]
        crate::ui_test_support::record("table rail separator paint",segment);
    }
}

/// ScrollArea supplies viewport coordinates relative to its content origin.
/// Intersect with the actual physical viewport, not egui's expanded clip
/// margin: overscan rows must never paint past the table frame.
fn strict_viewport_clip(body:&Ui,viewport:Rect)->Rect{
    viewport.translate(body.max_rect().min.to_vec2()).intersect(body.clip_rect())
}

/// Inline tables share the parent's scroll; stop at the current row cursor,
/// not the parent's minimum/maximum rectangle or the following freight form.
fn finish_inline(ui:&Ui,header:Rect){
    let bottom=ui.cursor().top().max(header.bottom());
    finish(ui,header,Rect::from_min_max(header.min,
        egui::pos2(header.right(),bottom)));
}

/// Shared management table container policy. The caller owns its layout
/// scope; return the preceding vertical gap for existing explicit restores.
/// Column widths, row heights, table IDs and header positions stay unchanged.
pub(crate) fn restore_management_table_spacing(ui:&mut Ui,previous:f32){
    ui.spacing_mut().item_spacing.y=previous;
}

pub(crate) struct TableContainerStyle{gap:f32,scroll:egui::style::ScrollStyle}
pub(crate) fn management_table_container_style(ui:&mut Ui)->TableContainerStyle{
    let previous=TableContainerStyle{gap:ui.spacing().item_spacing.y,scroll:ui.spacing().scroll.clone()};
    ui.spacing_mut().scroll=crate::scrollbar::management_table_scroll_style();
    ui.spacing_mut().item_spacing.y=0.0;
    previous
}
pub(crate) fn restore_management_table_style(ui:&mut Ui,previous:TableContainerStyle){
    ui.spacing_mut().scroll=previous.scroll;
    restore_management_table_spacing(ui,previous.gap);
}

/// Shared fixed-column geometry for headers and data rows. The existing
/// table policy supplies widths, height and gap.
pub(crate) fn management_table_cells<const N:usize>(
    origin:egui::Pos2,widths:&[f32;N],height:f32,gap:f32
)->[Rect;N]{
    let mut cells=column_rects(origin,widths,height,gap);
    std::array::from_fn(|_|cells.next().expect("fixed table column count"))
}
/// Dynamic and fixed columns use the exact same cumulative edges.
fn column_rects<'a>(origin:egui::Pos2,widths:&'a [f32],height:f32,gap:f32)->impl Iterator<Item=Rect>+'a{
    let mut x=origin.x;
    widths.iter().map(move |&width|{
        let rect=Rect::from_min_size(egui::pos2(x,origin.y),Vec2::new(width,height));
        x+=width+gap;
        rect
    })
}

fn paint_management_table_row_background(painter:&egui::Painter,rect:Rect,index:usize){
    painter.rect_filled(rect,0.0,theme::management_table_row_fill(index));
}

/// Interactive table rows retain the standard alternating background when idle.
/// The hover surface is owned by the table, not by an individual screen.
pub(crate) fn paint_management_row_surface(painter:&egui::Painter,rect:Rect,index:usize,selected:bool,hovered:bool){
    if selected{crate::highlight::paint_fill(painter,rect,crate::highlight::Geometry::TableRow,crate::highlight::Role::Selected);}
    else if hovered{crate::highlight::paint_fill(painter,rect,crate::highlight::Geometry::TableRow,crate::highlight::Role::RowHover);}
    else{paint_management_table_row_background(painter,rect,index);}
}

/// All table rows use the same filled 1pt rule inside the bottom edge.
/// Do not center a stroke on the boundary: clipping would halve its width.
fn row_rule_rect(rect:Rect)->Rect{
    let top=(rect.bottom()-theme::SOFT_DIVIDER_WIDTH).max(rect.top());
    Rect::from_min_max(egui::pos2(rect.left(),top),rect.right_bottom())
}
pub(crate) fn paint_management_table_row_rule(painter:&egui::Painter,rect:Rect){
    theme::paint_management_table_rule(painter,row_rule_rect(rect),theme::TableRule::Row);
}

/// Structural grid rules retain their original native paint layer and order.
/// A measured frame owns the outermost point, not an estimated row index.
/// Inline lists mask the parent capture and keep their own direct renderer.
#[derive(Clone)]
struct DeferredGridEdge{painter:egui::Painter,slot:egui::layers::ShapeIdx,rect:Rect,rule:theme::TableRule}
#[derive(Clone)]
struct DeferredSelection{painter:egui::Painter,slot:egui::layers::ShapeIdx,rect:Rect,caps:SelectionCaps}
#[derive(Clone,Default)]
struct CapturedEdges{grid:Vec<DeferredGridEdge>,selection:Vec<DeferredSelection>}
type GridEdgeStack=Vec<Option<CapturedEdges>>;
fn grid_edge_stack_id()->egui::Id{egui::Id::new("shared-table-grid-edge-stack")}
struct GridEdgeCapture{ctx:egui::Context,active:bool}
impl GridEdgeCapture{
    fn begin(ui:&Ui)->Self{Self::push(ui,Some(CapturedEdges::default()))}
    fn direct(ui:&Ui)->Self{Self::push(ui,None)}
    fn push(ui:&Ui,edges:Option<CapturedEdges>)->Self{
        ui.ctx().data_mut(|data|data.get_temp_mut_or_default::<GridEdgeStack>(grid_edge_stack_id()).push(edges));
        Self{ctx:ui.ctx().clone(),active:true}
    }
    fn take(&mut self)->CapturedEdges{
        self.active=false;
        self.ctx.data_mut(|data|data.get_temp_mut_or_default::<GridEdgeStack>(grid_edge_stack_id()).pop().flatten().unwrap_or_default())
    }
    fn finish(mut self,frame:Rect,separator:Option<Rect>){
        let interior=frame.shrink(theme::FRAME_STROKE_WIDTH);
        let edges=self.take();
        for edge in edges.grid{
            let rect=edge.rect.intersect(interior);
            if rect.is_positive(){
                edge.painter.set(edge.slot,theme::management_table_rule_shape(rect,edge.rule));
            }
        }
        for edge in edges.selection{
            edge.painter.set(edge.slot,selection_edge_shape(edge.rect,edge.caps,Some((frame,separator))));
        }
    }
}
impl Drop for GridEdgeCapture{
    fn drop(&mut self){if self.active{let _=self.take();}}
}
fn paint_grid_rule(ui:&Ui,painter:&egui::Painter,rect:Rect,rule:theme::TableRule){
    let active=ui.ctx().data_mut(|data|data.get_temp_mut_or_default::<GridEdgeStack>(grid_edge_stack_id()).last().is_some_and(Option::is_some));
    if !active{theme::paint_management_table_rule(painter,rect,rule);return;}
    let slot=painter.add(egui::Shape::Noop);
    let painter=painter.clone();
    ui.ctx().data_mut(|data|{
        if let Some(Some(edges))=data.get_temp_mut_or_default::<GridEdgeStack>(grid_edge_stack_id()).last_mut(){
            edges.grid.push(DeferredGridEdge{painter,slot,rect,rule});
        }
    });
}
pub(crate) fn paint_management_row_edge(ui:&Ui,rect:Rect,outline:Option<crate::highlight::Role>){
    if let Some(role)=outline{
        crate::highlight::paint_outline(ui.painter(),rect,crate::highlight::Geometry::TableRow,role);
        return;
    }
    paint_grid_rule(ui,ui.painter(),row_rule_rect(rect),theme::TableRule::Row);
}

/// Fixed and variable row viewports share the minimum-width and zero-gap
/// rules. Retain the caller's existing width and height calculations.
fn management_table_row_body(ui:&mut Ui,width:f32){
    ui.apply_shared_width(crate::ui_layout::geometry::CardWidthPolicy::FillAvailable,width);
    ui.spacing_mut().item_spacing.y=0.0;
}


/// One minimum-width calculation for both sticky master tables and
/// other fixed-header management lists. The gutter supplied here is the
/// egui scrollbar allocation only (CONFLICT-003=A), without any spacer.
pub(crate) fn management_table_data_width(
    viewport_width:f32,scrollbar_gutter:f32,min_table_width:f32
)->f32{
    debug_assert!(scrollbar_gutter>=0.0 && scrollbar_gutter.is_finite());
    debug_assert!(viewport_width.is_finite() && min_table_width.is_finite());
    (viewport_width-scrollbar_gutter).max(min_table_width)
}


/// Shared management-table column separators. Freight Assignment and
/// Client Management both call this painter for header and body instead
/// of leaving vertical rules to independently implemented screen widgets.
///
/// The caller supplies DATA coordinates, not window coordinates. `region`
/// clips the header before its scrollbar gutter and keeps body rules inside
/// each virtualized row. Header bottom 2pt outline remains owned by the
/// shared `header_finish` function.
pub(crate) fn management_master_column_rules(
    ui:&Ui,region:Rect,boundaries:impl IntoIterator<Item=f32>
){
    let clip=region.intersect(ui.clip_rect());
    if clip.width()<=0.0 || clip.height()<=0.0{return;}
    let painter=ui.painter().with_shared_clip(clip);
    for x in boundaries{
        #[cfg(test)]
        crate::ui_test_support::record_component_geometry("table column divider",
            Rect::from_min_max(egui::pos2(x-0.5,region.top()),egui::pos2(x+0.5,region.bottom())),clip,None);
        if x>clip.left() && x<clip.right() {
            let half=theme::SOFT_DIVIDER_WIDTH/2.0;
            paint_grid_rule(ui,&painter,Rect::from_min_max(
                egui::pos2(x-half,region.top()),egui::pos2(x+half,region.bottom())
            ),theme::TableRule::Column);
        }
    }
}

/// The horizontal rule owns the last point of a body row. Header text
/// already excludes its dedicated two-point bottom band.
pub(crate) fn body_column_region(rect:Rect)->Rect{
    Rect::from_min_max(rect.min,egui::pos2(rect.right(),
        (rect.bottom()-theme::SOFT_DIVIDER_WIDTH).max(rect.top())))
}

/// Header and body use the same cell edges and inter-column midpoint.
pub(crate) fn management_table_column_rules(ui:&Ui,region:Rect,cells:&[Rect],gap:f32){
    management_master_column_rules(ui,region,
        cells.iter().take(cells.len().saturating_sub(1)).map(|cell|cell.right()+gap/2.0));
}


/// The existing header/viewport policies are mutually exclusive, not separate
/// table designs. Only this entry point owns perimeter finalization.
pub(crate) enum Header{
    Sticky(f32),
    List(f32),
    WithoutToolbar(f32),
    AvailableWidth(f32),
}

pub(crate) fn show<R>(
    ui:&mut Ui,header:Header,
    draw:impl FnOnce(&mut Ui,ManagementTableHeader)->(TableBody,R),
)->R{
    let layout=match header{
        Header::Sticky(width)=>management_sticky_table_header(ui,width),
        Header::List(width)=>management_list_table_header(ui,width),
        Header::WithoutToolbar(width)=>management_sticky_table_header_without_toolbar(ui,width),
        Header::AvailableWidth(width)=>{
            let viewport=ui.available_width().max(1.0);
            allocate_management_table_header(ui,viewport,width)
        },
    };
    // Draw directly on the existing UI; do not allocate a scope or alter
    // persistent widget IDs, the scroll salt, or keyboard focus.
    let edges=GridEdgeCapture::begin(ui);
    let (body,result)=draw(ui,layout);
    #[cfg(test)]
    {
        crate::ui_test_support::record("scroll rail",Rect::from_min_max(
            body.inner_rect.min,egui::pos2(layout.header_rect.right(),body.inner_rect.bottom())));
        crate::ui_test_support::record("table native outer",Rect::from_min_max(
            body.inner_rect.min,egui::pos2(layout.header_rect.right(),body.outer_bottom)));
    }
    let geometry=TableGeometry::new(layout,body);
    edges.finish(geometry.frame,geometry.separator);
    geometry.paint(ui);
    result
}

/// Registry column minima plus the number of leading text columns that
/// share surplus space. Numeric/action columns keep their fixed geometry.
pub(crate) struct RegistryColumns<const N:usize>{
    base:[f32;N],
    stretch:usize,
    left_text_headings:bool,
    redistribution:Option<([f32;N],usize,f32)>,
}
impl<const N:usize> From<[f32;N]> for RegistryColumns<N>{
    fn from(base:[f32;N])->Self{Self{base,stretch:1,left_text_headings:false,redistribution:None}}
}
impl<const N:usize> RegistryColumns<N>{
    pub(crate) fn balanced_text(base:[f32;N],stretch:usize)->Self{
        Self{base,stretch:stretch.clamp(1,N),left_text_headings:false,redistribution:None}
    }
    /// Align leading text headings to their editable cells without changing other registries.
    pub(crate) fn left_text_headings(mut self)->Self{
        self.left_text_headings=true;
        self
    }
    /// Retain each specified fraction of its resolved width and transfer
    /// the released space to one column. Fixed columns use a scale of 1.
    pub(crate) fn redistribute_to(self,scales:[f32;N],target:usize)->Self{
        assert!(scales.iter().all(|scale|(0.0..=1.0).contains(scale)));
        self.redistribute_with_minimum(scales,target,0.0)
    }
    /// Growth of fixed columns is paid for by the remainder column.
    /// Widen the scrollable table minimum when the viewport is too narrow.
    pub(crate) fn redistribute_with_minimum(mut self,scales:[f32;N],target:usize,min:f32)->Self{
        assert!(target<N && scales[target]==1.0 && min.is_finite() && min>=0.0);
        assert!(scales.iter().all(|scale|scale.is_finite()&&*scale>0.0));
        self.redistribution=Some((scales,target,min));
        self
    }
    /// The action column is fixed, never part of the stretching data columns.
    /// Preserve the approved baseline, but reserve the complete button group.
    pub(crate) fn with_registry_action_minimum(mut self,button_width:f32,count:usize)->Self{
        assert!(N>self.stretch&&count>0&&button_width.is_finite()&&button_width>0.0);
        let required=count as f32*button_width
            +(count-1) as f32*theme::SPACE_8+2.0*MANAGEMENT_TABLE_ACTION_INSET;
        self.base[N-1]=self.base[N-1].max(required);
        self
    }
    fn minimum_width(&self,gap:f32)->f32{
        let base=column_span(&self.base,gap);
        let Some((scales,target,min))=self.redistribution else{return base};
        let remainder=self.base[target]+self.base.iter().zip(scales)
            .map(|(width,scale)|width*(1.0-scale)).sum::<f32>();
        let slope=(scales.iter().take(self.stretch).map(|scale|1.0-scale).sum::<f32>()
            +if target<self.stretch{1.0}else{0.0})/self.stretch as f32;
        assert!(slope>=0.0);
        if remainder>=min{return base;}
        assert!(slope>0.0);
        base+((min-remainder)/slope).ceil()
    }
    fn widths(&self,available:f32,gap:f32)->[f32;N]{
        let mut widths=self.base;
        let minimum=column_span(&self.base,gap);
        let extra=(available.max(self.minimum_width(gap))-minimum).max(0.0)/self.stretch as f32;
        for width in widths.iter_mut().take(self.stretch){*width+=extra;}
        if let Some((scales,target,_))=self.redistribution{
            let mut released=0.0;
            for (width,scale) in widths.iter_mut().zip(scales){
                let retained=*width*scale;
                released+=*width-retained;
                *width=retained;
            }
            widths[target]+=released;
        }
        widths
    }
}

/// Single-line registry tables share the 42pt compact management row policy.
/// Callers already lay out their toolbar divider or section heading; use a
/// bare header here, never the history-only missing-toolbar reservation.
pub(crate) fn registry_table<const N:usize>(
    ui:&mut Ui,id:impl std::hash::Hash,labels:[&str;N],columns:impl Into<RegistryColumns<N>>,
    height:f32,count:usize,selected:impl Fn(usize)->bool,
    draw:impl FnMut(&mut Ui,[Rect;N],usize,Rect),
)->Rect{
    registry_table_inner(ui,id,labels,columns,height,false,false,count,count,None,|index|RowTone::SelectedIf(selected(index)),draw)
}

/// A worksheet reserves a fixed number of row slots even before data exists.
/// Placeholder slots paint only the shared row/grid geometry: they never invoke
/// selection or business cell callbacks, nor receive the row hover highlight.
pub(crate) fn registry_table_min_rows<const N:usize>(
    ui:&mut Ui,id:impl std::hash::Hash,labels:[&str;N],columns:impl Into<RegistryColumns<N>>,
    minimum_rows:usize,count:usize,selected:impl Fn(usize)->bool,
    draw:impl FnMut(&mut Ui,[Rect;N],usize,Rect),
)->Rect{
    let height=minimum_rows as f32*theme::MANAGEMENT_COMPACT_ROW_HEIGHT;
    registry_table_inner(ui,id,labels,columns,height,true,false,count,count.max(minimum_rows),None,|index|RowTone::SelectedIf(selected(index)),draw)
}

/// Reserve the configured viewport independently of the data count.
/// Paint only real rows; unused space belongs to the card, not a placeholder grid.
pub(crate) fn registry_table_reserved_rows<const N:usize>(
    ui:&mut Ui,id:impl std::hash::Hash,labels:[&str;N],columns:impl Into<RegistryColumns<N>>,
    reserved_rows:usize,count:usize,reveal:Option<usize>,tone:impl Fn(usize)->RowTone,
    draw:impl FnMut(&mut Ui,[Rect;N],usize,Rect),
)->Rect{
    let height=reserved_rows as f32*theme::MANAGEMENT_COMPACT_ROW_HEIGHT;
    let viewport=registry_table_inner(ui,id,labels,columns,height,true,true,count,count,reveal,tone,draw);
    #[cfg(test)]
    crate::ui_test_support::record_component_geometry("reserved registry viewport",viewport,ui.clip_rect(),None);
    viewport
}

/// Keep the vacant portion inside the table frame without drawing empty rows.
pub(crate) fn registry_table_framed_rows<const N:usize>(
    ui:&mut Ui,id:impl std::hash::Hash,labels:[&str;N],columns:impl Into<RegistryColumns<N>>,
    reserved_rows:usize,count:usize,tone:impl Fn(usize)->RowTone,
    draw:impl FnMut(&mut Ui,[Rect;N],usize,Rect),
)->Rect{
    let height=reserved_rows as f32*theme::MANAGEMENT_COMPACT_ROW_HEIGHT;
    let viewport=registry_table_inner(ui,id,labels,columns,height,true,false,count,count,None,tone,draw);
    #[cfg(test)]
    crate::ui_test_support::record_component_geometry("framed registry viewport",viewport,ui.clip_rect(),None);
    viewport
}

fn registry_table_inner<const N:usize>(
    ui:&mut Ui,id:impl std::hash::Hash,labels:[&str;N],columns:impl Into<RegistryColumns<N>>,
    height:f32,reserve_rows:bool,real_rows_only:bool,count:usize,display_count:usize,reveal:Option<usize>,tone:impl Fn(usize)->RowTone,
    mut draw:impl FnMut(&mut Ui,[Rect;N],usize,Rect),
)->Rect{
    let gap=theme::SPACE_8;
    let columns=columns.into();
    let minimum=columns.minimum_width(gap);
    let spacing=crate::table::management_table_container_style(ui);
    // With no placeholder rows, the physical viewport and painted table
    // have different extents until the real rows fill the reserved budget.
    let content_height=display_count as f32*theme::MANAGEMENT_COMPACT_ROW_HEIGHT;
    // Reserve ten rows for settings, but paint only real content when it fits.
    // The common rail separator belongs to the painted frame in every state.
    let viewport_width=ui.available_rect_before_wrap().intersect(ui.clip_rect()).width().max(1.0);
    let horizontal=minimum>(viewport_width-ui.spacing().scroll.allocated_width()).max(1.0)+0.01;
    let fitting=real_rows_only&&!horizontal&&content_height<=height;
    let short_content=fitting&&content_height<height;
    let inner=crate::table::show(ui,crate::table::Header::List(minimum),|ui,layout|{
        let widths=columns.widths(layout.table_width,gap);
        let mut row_left=None;
        // A minimum-row worksheet lives in a scrollable parent. Its own
        // row budget must not collapse to the parent's remaining height.
        let viewport_height=if reserve_rows{height.max(1.0)}
            else{height.min(ui.available_height()).max(1.0)};
        let viewport=crate::table::Viewport{width:layout.table_width,height:viewport_height};
        let output=fixed_rows_with_minimum_height(ui,viewport,id,
            theme::MANAGEMENT_COMPACT_ROW_HEIGHT,display_count,true,None,
            if reserve_rows{viewport_height}else{theme::MANAGEMENT_COMPACT_ROW_HEIGHT},reveal,|body,visible|{
            let origin=body.max_rect().min;
            let first=visible.start;
            for index in visible{
                let rect=crate::table::fixed_row_rect(origin,index,first,layout.table_width,
                    theme::MANAGEMENT_COMPACT_ROW_HEIGHT);
                row_left.get_or_insert(rect.left());
                let real=index<count;
                let presentation=if real{RowTone::in_sequence(index,count,&tone)}else{RowTone::Alternating};
                crate::table::fixed_row(body,index,rect,index,&widths,gap,presentation,|row,cells|{
                    if real{
                        #[cfg(test)]
                        crate::ui_test_support::record_component_geometry("registry grid row",rect,row.clip_rect(),None);
                        draw(row,cells,index,rect);
                    }
                });
            }
        });
        let cells=crate::table::management_table_cells(
            egui::pos2(row_left.unwrap_or(layout.header_rect.left()-output.state.offset.x),
                layout.header_rect.top()),&widths,layout.header_rect.height(),gap);
        crate::table::header_columns(ui,layout.header_rect,layout.header_content_rect,&cells,gap,|ui,area|{
            for (i,cell) in cells.iter().enumerate(){
                crate::table::heading(ui,*cell,area,cell.intersect(area),
                    if i==0||(columns.left_text_headings&&i<columns.stretch){crate::table::HeadingAlign::Left(theme::SPACE_8)}
                    else{crate::table::HeadingAlign::Center{min_left:None}},
                    typography::management_table_header_galley(ui,labels[i]),None);
            }
        });
        let frame_body=if short_content{
            let bottom=if display_count==0{layout.header_rect.bottom()}
                else{output.inner_rect.top()+content_height};
            output.geometry.shorten(bottom)
        }else{output.geometry};
        // Return the actual reserved viewport for stable card/footer allocation.
        (frame_body,output.inner_rect)
    });
    restore_management_table_style(ui,spacing);
    inner
}
/// A bounded modal preserves its maximum row reservation independently of
/// data count. None retains the existing settings-page reservation exactly.
pub(crate) fn registry_table_reserved_rows_with_budget<const N:usize>(
    ui:&mut Ui,id:impl std::hash::Hash,labels:[&str;N],columns:impl Into<RegistryColumns<N>>,
    reserved_rows:usize,body_budget:Option<f32>,count:usize,reveal:Option<usize>,tone:impl Fn(usize)->RowTone,
    draw:impl FnMut(&mut Ui,[Rect;N],usize,Rect),
)->Rect{
    let Some(budget)=body_budget else{
        return registry_table_reserved_rows(ui,id,labels,columns,reserved_rows,count,reveal,tone,draw);
    };
    let columns=columns.into();
    let rail=crate::scrollbar::management_table_scroll_style().allocated_width();
    let width=ui.available_rect_before_wrap().intersect(ui.clip_rect()).width().floor().max(1.0);
    let horizontal=columns.minimum_width(theme::SPACE_8)>(width-rail).max(1.0)+0.01;
    let chrome=theme::MANAGEMENT_TABLE_HEADER_HEIGHT+if horizontal{rail}else{0.0};
    let target=reserved_rows as f32*theme::MANAGEMENT_COMPACT_ROW_HEIGHT;
    let height=target.min((budget-chrome).floor().max(1.0));
    // Native minimum scrolled height is the inner height. Include the
    // horizontal rail in the outer footprint, not the row budget.
    let (_frame,viewport)=crate::ui_layout::geometry::fixed_detached_row(
        ui,Vec2::new(width,chrome+height),egui::Layout::top_down(Align::Min),|body|
            registry_table_inner(body,id,labels,columns,height,true,true,count,count,reveal,tone,draw));
    #[cfg(test)]
    {
        crate::ui_test_support::record_component_geometry("reserved registry frame",_frame,ui.clip_rect(),None);
        crate::ui_test_support::record_component_geometry("reserved registry viewport",viewport,ui.clip_rect(),None);
    }
    viewport
}

/// A compact one-column file picker uses the same heading, row hit target,
/// overflow tooltip and gutters as other selectable tables.
pub(crate) fn received_file_table<'a>(
    ui:&mut Ui,files:impl Iterator<Item=(&'a str,String)>,enabled:bool
)->Option<&'a str>{
    let files:Vec<_>=files.collect();
    let mut chosen=None;
    registry_table_reserved_rows(ui,"reception-received-files",["파일명"],[0.0],
        files.len().min(4),files.len(),None,|_|RowTone::Interactive(enabled),
        |row,[cell],index,rect|{
            let (key,name)=&files[index];
            let hit=registry_row_hit(row,rect,row.make_persistent_id(key),enabled);
            registry_cell(row,cell,name,typography::ManagementTableCellRole::Text,false,(key,"filename"));
            if hit.clicked(){chosen=Some(*key);}
        },
    );
    chosen
}

/// The totals are a fixed one-row money table. With details visible its
/// frame starts at their bottom edge; it never owns a scroll viewport.
pub(crate) const fn registry_summary_footer_height()->f32{
    theme::MANAGEMENT_TABLE_HEADER_HEIGHT+theme::MANAGEMENT_COMPACT_ROW_HEIGHT
}
pub(crate) fn registry_summary_footer<const N:usize>(
    ui:&mut Ui,table:Option<Rect>,labels:[&str;N],amounts:[Option<i64>;N],
){
    let width=ui.available_width().floor();
    let height=registry_summary_footer_height();
    crate::ui_layout::geometry::fixed_detached_row(
        ui,egui::vec2(width,height),egui::Layout::top_down(Align::Min),|summary|{
            let slot=summary.max_rect();
            let frame=table.map_or(slot,|detail|Rect::from_min_max(
                egui::pos2(detail.left(),detail.bottom()),egui::pos2(detail.right(),slot.bottom())));
            let header=Rect::from_min_size(frame.min,egui::vec2(frame.width(),theme::MANAGEMENT_TABLE_HEADER_HEIGHT));
            let row=Rect::from_min_max(egui::pos2(frame.left(),header.bottom()),frame.max);
            let gap=theme::SPACE_8;
            let widths=[((frame.width()-gap*(N.saturating_sub(1) as f32))/N.max(1) as f32).max(1.0);N];
            let cells=management_table_cells(header.min,&widths,header.height(),gap);
            header_columns(summary,header,header,&cells,gap,|ui,area|{
                for (cell,label) in cells.into_iter().zip(labels){
                    heading(ui,cell,area,cell.intersect(area),HeadingAlign::Left(theme::SPACE_8),
                        typography::management_table_header_galley(ui,label),None);
                }
            });
            fixed_row(summary,"registry-summary-values",row,0,&widths,gap,RowTone::Alternating,|ui,cells|{
                for (cell,amount) in cells.into_iter().zip(amounts){
                    worksheet_money_amount(ui,cell,amount,theme::TextState::Normal);
                }
            });
            let edge=theme::SOFT_DIVIDER_WIDTH;
            for x in [frame.left(),frame.right()-edge]{
                theme::paint_management_table_rule(summary.painter(),Rect::from_min_size(
                    egui::pos2(x,frame.top()),egui::vec2(edge,frame.height())),theme::TableRule::Column);
            }
            if table.is_none(){
                let top=Rect::from_min_size(frame.min,egui::vec2(frame.width(),edge));
                theme::paint_management_table_rule(summary.painter(),top,theme::TableRule::Row);
            }
            #[cfg(test)]
            crate::ui_test_support::record_component_geometry("registry summary footer",frame,summary.clip_rect(),None);
        });
}

pub(crate) fn registry_cell(ui:&Ui,rect:Rect,value:&str,role:typography::ManagementTableCellRole,
    center:bool,id:impl std::hash::Hash){
    crate::table::paint_management_text_cell(ui,rect.shrink2(Vec2::new(theme::SPACE_8,0.0)),
        value,value,role,if center{egui::Align2::CENTER_CENTER}else{egui::Align2::LEFT_CENTER},
        id,false);
}
/// Long captions in bounded tables use a measured ellipsis, never a
/// half-painted glyph at the edge, and retain their full hover text.
pub(crate) fn registry_fitted_text_cell(ui:&Ui,rect:Rect,value:&str,id:impl std::hash::Hash){
    let content=rect.shrink2(Vec2::new(theme::SPACE_8,0.0));
    let visible=content.intersect(ui.clip_rect());
    if !visible.is_positive(){return;}
    let role=typography::ManagementTableCellRole::Text;
    let ink=typography::management_table_cell_color_with_state(role,theme::TextState::Normal);
    let label=crate::text_fit::reception_ellipsized_product(value,(visible.right()-content.left()-0.5).max(0.0),
        |candidate|typography::management_table_cell_galley(ui,candidate,role).size().x);
    let galley=typography::management_table_cell_galley(ui,&label,role);
    paint_management_caption(ui,content,visible,value,galley,ink,egui::Align2::LEFT_CENTER,id,label!=value);
}
/// Read-only chips use the same CompactTag surface as the editor, with
/// no delete icon or nested layout. The table owns its fixed row and click.
pub(crate) fn paint_tag_blocks(ui:&Ui,cell:Rect,tags:&[String],id:impl std::hash::Hash){
    if tags.is_empty()||!cell.is_positive(){return;}
    let clip=cell.intersect(ui.clip_rect());
    if !clip.is_positive(){return;}
    let gap=theme::SPACE_8;
    let make=|text:&str|crate::popup::TagChip::new(ui,text,false);
    let width=|chip:&crate::popup::TagChip|chip.size().x;
    let draw=|x:f32,chip:crate::popup::TagChip|{
        let height=chip.size().y.min(cell.height());
        let rect=Rect::from_min_size(egui::pos2(x,cell.center().y-height*0.5),
            Vec2::new(chip.size().x,height));
        chip.paint(ui,rect,clip);
        #[cfg(test)]
        crate::ui_test_support::record("table tag chip",rect);
    };
    let mut x=cell.left();
    let mut shown=0;
    for (index,tag) in tags.iter().enumerate(){
        let galley=make(tag);
        let remaining=tags.len()-index-1;
        let reserve=if remaining>0{gap+width(&make(&format!("+{remaining}")))}else{0.0};
        if x+width(&galley)+reserve>cell.right(){break;}
        let advance=width(&galley)+gap;
        draw(x,galley);
        x+=advance;
        shown+=1;
    }
    if shown<tags.len(){
        let marker=make(&format!("+{}",tags.len()-shown));
        if x+width(&marker)<=cell.right(){draw(x,marker);}
    }
    overflow_region_tooltip(ui,cell,ui.make_persistent_id(id),
        shown<tags.len()||clip.width()+0.5<cell.width(),&tags.join("\n"));
}
pub(crate) fn registry_tag_cell(ui:&Ui,rect:Rect,tags:&[String],id:impl std::hash::Hash){
    paint_tag_blocks(ui,rect.shrink2(Vec2::new(theme::SPACE_8,0.0)),tags,id);
}
pub(crate) fn registry_actions<R>(ui:&mut Ui,cell:Rect,span:f32,draw:impl FnOnce(&mut Ui)->R)->R{
    let slot=Rect::from_center_size(cell.center(),Vec2::new(span,cell.height()));
    ui.scope_builder(egui::UiBuilder::new().aligned_max_rect(crate::ui_layout::geometry::aligned_rect(slot))
        .layout(egui::Layout::right_to_left(Align::Center)),|actions|{
            actions.restrict_shared_clip(actions.clip_rect().intersect(cell));
            draw(actions)
        }).inner
}

/// Docked reception scrolls the complete goods form, unlike a sticky
/// registry table. Paint its reserved rail from the outer viewport so
/// the native scroll child's narrower clip cannot erase the blank cell.
pub(crate) struct ReceptionInlineRail{
    painter:egui::Painter,
    viewport:Rect,
    width:f32,
}
impl ReceptionInlineRail{
    pub(crate) fn new(ui:&Ui,width:f32)->Self{
        let viewport=ui.available_rect_before_wrap();
        Self{painter:ui.painter().with_shared_clip(viewport),viewport,width}
    }

    fn paint(&self,ui:&Ui,header:Rect,bottom:f32){
        let right=self.viewport.right();
        let left=(right-self.width).max(self.viewport.left());
        let clip=Rect::from_min_max(
            egui::pos2(self.viewport.left(),ui.clip_rect().top()),
            egui::pos2(right,ui.clip_rect().bottom())
        ).intersect(self.viewport);
        let painter=self.painter.with_shared_clip(clip);
        let frame=Rect::from_min_max(
            egui::pos2(self.viewport.left(),header.top()),
            egui::pos2(right,bottom.max(header.bottom()))
        );
        let blank_header=Rect::from_min_max(
            egui::pos2(left,header.top()),egui::pos2(right,header.bottom())
        );
        painter.rect_filled(blank_header,0.0,theme::surface_palette(theme::SurfaceRole::TableHeader,theme::VisualState::Normal).fill);
        painter.rect_filled(Rect::from_min_max(
            egui::pos2(left,header.bottom()-theme::MANAGEMENT_TABLE_HEADER_OUTLINE_HEIGHT),
            blank_header.max
        ),0.0,theme::border_ink(theme::BorderRole::TableHeader));
        let half=theme::FRAME_STROKE_WIDTH*0.5;
        let separator=Rect::from_min_max(
            egui::pos2(left-half,frame.top()+theme::FRAME_STROKE_WIDTH),
            egui::pos2(left+half,frame.bottom())
        );
        if self.width>0.0 && left>frame.left(){
            paint_rail_separator(&painter,separator,frame,header.bottom());
        }
        paint_frame_with_painter(&painter,frame);
        #[cfg(test)]
        {
            crate::ui_test_support::record("reception rail header",blank_header);
            crate::ui_test_support::record("reception rail separator",separator);
            crate::ui_test_support::record("reception table perimeter",frame);
        }
    }
}

/// Shared inline container: the docked reception variant supplies its
/// existing outer scroll rail; the worksheet inherits its enclosing scroll.
pub(crate) enum InlineHeader<'a>{
    ReceptionMoney{editable:bool,rail:&'a ReceptionInlineRail},
    #[cfg(test)]
    ReceptionDocked{editable:bool,rail:&'a ReceptionInlineRail},
    #[cfg(test)]
    ReceptionVat{editable:bool,rail:Option<&'a ReceptionInlineRail>,all:Option<&'a mut bool>,enabled:bool},
}
pub(crate) fn inline<R>(
    ui:&mut Ui,header:InlineHeader<'_>,draw:impl FnOnce(&mut Ui)->R
)->R{
    let _direct_edges=GridEdgeCapture::direct(ui);
    let (rect,rail)=match header{
        InlineHeader::ReceptionMoney{editable,rail}=>(reception_items_header_impl(ui,editable,true,None,false,true),Some(rail)),
        #[cfg(test)]
        InlineHeader::ReceptionDocked{editable,rail}=>(reception_items_header(ui,editable),Some(rail)),
        #[cfg(test)]
        InlineHeader::ReceptionVat{editable,rail,all,enabled}=>(reception_items_header_with_vat(ui,editable,true,all,enabled),rail),
    };
    let result=draw(ui);
    if let Some(rail)=rail{
        rail.paint(ui,rect,ui.cursor().top());
    }else{
        finish_inline(ui,rect);
    }
    result
}

/// Body policies preserve rail behavior and existing scroll IDs.
#[derive(Clone,Copy)]
pub(crate) struct Viewport {
    pub(crate) width:f32,
    pub(crate) height:f32,
}
fn viewport_scroll(ui:&Ui,viewport:Viewport,id:impl std::hash::Hash)->egui::ScrollArea{
    let scroll=management_fixed_table_scroll_area(ui,viewport.width);
    // Keep one shared compact row even in nested scroll layouts, where
    // egui may report no remaining height. The native 64pt default would
    // unnecessarily expand a single-row report; zero would collapse it.
    scroll.id_salt(id).max_height(viewport.height)
        .min_scrolled_height(theme::MANAGEMENT_COMPACT_ROW_HEIGHT)
        .auto_shrink([false,false])
}
pub(crate) fn fixed_rows<R>(
    ui:&mut Ui,viewport:Viewport,id:impl std::hash::Hash,
    row_height:f32,count:usize,draw:impl FnOnce(&mut Ui,std::ops::Range<usize>)->R,
)->TableScrollOutput<R>{
    fixed_rows_snapshot(ui,viewport,id,row_height,count,true,None,draw)
}
pub(crate) fn fixed_rows_snapshot<R>(
    ui:&mut Ui,viewport:Viewport,id:impl std::hash::Hash,
    row_height:f32,count:usize,ready:bool,keys:Option<&dyn Fn(usize)->Option<egui::Id>>,
    draw:impl FnOnce(&mut Ui,std::ops::Range<usize>)->R,
)->TableScrollOutput<R>{
    fixed_rows_with_minimum_height(ui,viewport,id,row_height,count,ready,keys,
        theme::MANAGEMENT_COMPACT_ROW_HEIGHT,None,draw)
}
fn fixed_rows_with_minimum_height<R>(
    ui:&mut Ui,viewport:Viewport,id:impl std::hash::Hash,
    row_height:f32,count:usize,ready:bool,keys:Option<&dyn Fn(usize)->Option<egui::Id>>,
    min_height:f32,reveal:Option<usize>,draw:impl FnOnce(&mut Ui,std::ops::Range<usize>)->R,
)->TableScrollOutput<R>{
    let rows=keys.map(|keys|crate::scrollbar::ScrollRows{count,key:keys,
        geometry:crate::scrollbar::RowGeometry::Fixed(row_height)});
    let scroll=viewport_scroll(ui,viewport,&id).min_scrolled_height(min_height);
    let (scroll,capture)=crate::scrollbar::ScrollCapture::begin(ui,&id,scroll,ready,rows);
    // Explicit one-frame row reveal takes priority over a restored snapshot.
    // Normal calls retain the original native scroll state.
    let scroll=if let Some(index)=reveal.filter(|&i|i<count){
        let offset=((index+1) as f32*row_height-viewport.height).max(0.0);
        scroll.scroll_offset(egui::vec2(0.0,offset))
    }else{scroll};
    let output=virtual_fixed_rows(scroll,ui,viewport.width,row_height,count,draw);
    let output=TableScrollOutput::measured(ui,output);
    capture.finish(ui,&output.native,rows);
    output
}
pub(crate) fn variable_rows_snapshot<R>(
    ui:&mut Ui,viewport:Viewport,id:impl std::hash::Hash,rows_id:impl std::hash::Hash,
    offsets:&[f32],ready:bool,keys:Option<&dyn Fn(usize)->Option<egui::Id>>,
    draw:impl FnOnce(&mut Ui,egui::Pos2,std::ops::Range<usize>)->R,
)->TableScrollOutput<R>{
    debug_assert!(!offsets.is_empty());
    let count=offsets.len().saturating_sub(1);
    let rows=keys.map(|keys|crate::scrollbar::ScrollRows{count,key:keys,
        geometry:crate::scrollbar::RowGeometry::Variable(offsets)});
    let scroll=viewport_scroll(ui,viewport,&id);
    let (scroll,capture)=crate::scrollbar::ScrollCapture::begin(ui,&id,scroll,ready,rows);
    let output=scroll.show_viewport(ui,|body,visible|{
        management_table_row_body(body,viewport.width);
        crate::ui_layout::geometry::reserve_min_height(body,*offsets.last().unwrap_or(&0.0));
        let first=offsets.partition_point(|value|*value<=visible.top())
            .saturating_sub(1).min(count);
        let last=offsets.partition_point(|value|*value<=visible.bottom())
            .saturating_add(1).min(count);
        let origin=body.max_rect().min;
        let visible_rect=Rect::from_min_size(
            egui::pos2(origin.x,origin.y+offsets[first]),
            Vec2::new(viewport.width,(offsets[last]-offsets[first]).max(0.0)));
        let visible_rect=crate::ui_layout::geometry::aligned_rect(visible_rect);
        let clip=strict_viewport_clip(body,visible);
        body.scope_builder(egui::UiBuilder::new().id_salt(rows_id).aligned_max_rect(visible_rect),|visible|{
            visible.spacing_mut().item_spacing.y=0.0;
            visible.restrict_shared_clip(clip);
            visible.skip_ahead_auto_ids(first);
            draw(visible,origin,first..last)
        }).inner
    });
    let output=TableScrollOutput::measured(ui,output);
    capture.finish(ui,&output.native,rows);
    output
}
pub(crate) fn fixed_row_rect(origin:egui::Pos2,index:usize,first:usize,width:f32,height:f32)->Rect{
    crate::ui_layout::geometry::aligned_rect(Rect::from_min_max(
        egui::pos2(origin.x,origin.y+(index-first) as f32*height),
        egui::pos2(origin.x+width,origin.y+((index-first) as f32+1.0)*height)))
}
pub(crate) fn row_scope<R>(
    ui:&mut Ui,id:impl std::hash::Hash,rect:Rect,draw:impl FnOnce(&mut Ui)->R,
)->egui::InnerResponse<R>{
    ui.scope_builder(egui::UiBuilder::new().id_salt(id).aligned_max_rect(crate::ui_layout::geometry::aligned_rect(rect))
        .layout(egui::Layout::top_down(egui::Align::Min)),|row|{
            row.restrict_shared_clip(rect);
            draw(row)
        })
}
#[derive(Clone,Copy)]
pub(crate) struct SelectionCaps{top:bool,bottom:bool}

#[derive(Clone,Copy)]
pub(crate) enum RowTone{Alternating,Interactive(bool),SelectedIf(bool),SelectedRun(SelectionCaps)}
impl RowTone{
    fn selection_caps(self)->Option<SelectionCaps>{
        match self{
            Self::SelectedIf(true)=>Some(SelectionCaps{top:true,bottom:true}),
            Self::SelectedRun(caps)=>Some(caps),
            _=>None,
        }
    }
    /// Use data order, not just currently visible rows, to find the run edges.
    pub(crate) fn in_sequence(index:usize,count:usize,tone:impl Fn(usize)->Self)->Self{
        let current=tone(index);
        if current.selection_caps().is_none(){return current;}
        Self::SelectedRun(SelectionCaps{
            top:index==0||tone(index-1).selection_caps().is_none(),
            bottom:index+1==count||tone(index+1).selection_caps().is_none(),
        })
    }
}

fn selection_edge_shape(rect:Rect,caps:SelectionCaps,frame:Option<(Rect,Option<Rect>)>)->egui::Shape{
    let Some(stroke)=crate::highlight::palette(crate::highlight::Role::Selected).stroke
        else{return egui::Shape::Noop;};
    let mut border=rect;
    let mut left=true;
    let mut right=true;
    if let Some((frame,separator))=frame{
        let inset=theme::FRAME_STROKE_WIDTH;
        let data_right=separator.map_or(frame.right(),|rail|rail.center().x);
        // Only inset edges that meet table chrome. Do not invent a new side
        // where the real edge has scrolled beyond the viewport.
        left=rect.left()>=frame.left()-0.5;
        right=rect.right()<=data_right+0.5;
        border.min.x=rect.left().max(frame.left()+inset);
        border.max.x=rect.right().min(separator.map_or(frame.right()-inset,|rail|rail.left()));
        if (rect.bottom()-frame.bottom()).abs()<=0.5{border.max.y=frame.bottom()-inset;}
    }else if caps.top&&caps.bottom{
        return crate::highlight::outline_shape(rect,crate::highlight::Geometry::TableRow,stroke);
    }
    if !border.is_positive(){return egui::Shape::Noop;}
    let w=stroke.width.min(border.width()*0.5).min(border.height()*0.5);
    let x=border.left();let r=border.right();let y=border.top();let b=border.bottom();
    let side_top=if caps.top{y+w}else{y};
    let side_bottom=if caps.bottom{b-w}else{b};
    let mut parts=Vec::with_capacity(4);
    for (enabled,rect) in [
        (caps.top,Rect::from_min_max(border.min,egui::pos2(r,y+w))),
        (caps.bottom,Rect::from_min_max(egui::pos2(x,b-w),border.max)),
        (left,Rect::from_min_max(egui::pos2(x,side_top),egui::pos2(x+w,side_bottom))),
        (right,Rect::from_min_max(egui::pos2(r-w,side_top),egui::pos2(r,side_bottom))),
    ]{
        if enabled&&rect.is_positive(){parts.push(egui::Shape::rect_filled(rect,0.0,stroke.color));}
    }
    egui::Shape::Vec(parts)
}

fn paint_table_selection_edge(ui:&Ui,rect:Rect,caps:SelectionCaps){
    let active=ui.ctx().data_mut(|data|data.get_temp_mut_or_default::<GridEdgeStack>(grid_edge_stack_id()).last().is_some_and(Option::is_some));
    if !active{ui.painter().add(selection_edge_shape(rect,caps,None));return;}
    let painter=ui.painter().clone();
    let slot=painter.add(egui::Shape::Noop);
    ui.ctx().data_mut(|data|{
        if let Some(Some(edges))=data.get_temp_mut_or_default::<GridEdgeStack>(grid_edge_stack_id()).last_mut(){
            edges.selection.push(DeferredSelection{painter,slot,rect,caps});
        }
    });
}
pub(crate) fn fixed_row<const N:usize>(
    ui:&mut Ui,id:impl std::hash::Hash,rect:Rect,index:usize,
    widths:&[f32;N],gap:f32,tone:RowTone,draw:impl FnOnce(&mut Ui,[Rect;N]),
){
    row_scope(ui,id,rect,|row|{
        row.shared_allocate_exact_size(rect.size(),egui::Sense::hover());
        #[cfg(test)]
        crate::ui_test_support::record_highlight_target("table row",rect,row.clip_rect());
        let selection=tone.selection_caps();
        let selected=selection.is_some();
        let hovered=matches!(tone,RowTone::SelectedIf(false)|RowTone::Interactive(true))&&row.is_enabled()&&row.rect_contains_pointer(rect);
        paint_management_row_surface(row.painter(),rect,index,selected,hovered);
        let cells=management_table_cells(rect.min,widths,rect.height(),gap);
        draw(row,cells);
        // A horizontal edge owns the last point of every grid intersection.
        let grid=body_column_region(rect);
        management_table_column_rules(row,grid,&cells,gap);
        // Interior seams keep their ordinary grid rule, never a selection cap.
        if selection.is_none_or(|caps|!caps.bottom){paint_management_row_edge(row,rect,None);}
        if let Some(caps)=selection{paint_table_selection_edge(row,rect,caps);}
    });
}
/// Only column content and business sort state are supplied by the caller.
pub(crate) fn header_columns<R>(
    ui:&mut Ui,header:Rect,content:Rect,cells:&[Rect],gap:f32,
    draw:impl FnOnce(&mut Ui,Rect)->R,
)->(Rect,R){
    let text=master_header_begin(ui,header,content);
    let result=draw(ui,text);
    management_table_column_rules(ui,text,cells,gap);
    header_finish(ui,header);
    (text,result)
}

/// Alignment policies retain each approved column's inset and narrow-width clamp.
#[derive(Clone,Copy)]
pub(crate) enum HeadingAlign{
    Left(f32),
    Right{inset:f32,min_left:Option<f32>},
    Center{min_left:Option<f32>},
}
pub(crate) fn heading_alignment(align:egui::Align2,left:f32,right:f32)->HeadingAlign{
    if align==egui::Align2::RIGHT_CENTER{HeadingAlign::Right{inset:right,min_left:None}}
    else if align==egui::Align2::CENTER_CENTER{HeadingAlign::Center{min_left:None}}
    else{HeadingAlign::Left(left)}
}
pub(crate) fn heading(
    ui:&Ui,cell:Rect,area:Rect,clip:Rect,align:HeadingAlign,
    label:std::sync::Arc<egui::Galley>,arrow:Option<(std::sync::Arc<egui::Galley>,Color32)>,
){
    let clip=clip.intersect(area).intersect(ui.clip_rect());
    if clip.width()<=0.0||clip.height()<=0.0{return;}
    let gap=if arrow.is_some(){theme::SPACE_4}else{0.0};
    let total=label.size().x+gap+arrow.as_ref().map_or(0.0,|(g,_)|g.size().x);
    let x=match align{
        HeadingAlign::Left(inset)=>cell.left()+inset,
        HeadingAlign::Right{inset,min_left}=>{
            let x=cell.right()-inset-total;
            min_left.map_or(x,|left|x.max(cell.left()+left))
        },
        HeadingAlign::Center{min_left}=>{
            let x=cell.center().x-total/2.0;
            min_left.map_or(x,|left|x.max(cell.left()+left))
        },
    };
    let label_width=label.size().x;
    let painter=ui.painter().with_shared_clip(clip);
    painter.galley(egui::pos2(x,area.center().y-label.size().y/2.0),label,theme::text_ink(theme::TextRole::Label,theme::TextState::Normal));
    if let Some((glyph,color))=arrow{
        painter.galley(egui::pos2(x+label_width+gap,area.center().y-glyph.size().y/2.0),glyph,color);
    }
}
pub(crate) fn sort_clicked(ui:&mut Ui,hit:Rect,id:impl std::hash::Hash)->bool{
    if hit.width()<=0.0||hit.height()<=0.0{return false;}
    let response=ui.interact(hit,ui.make_persistent_id(id),egui::Sense::click());
    #[cfg(test)]
    crate::ui_test_support::record_highlight_target("sort header",response.rect,ui.clip_rect());
    #[cfg(test)]
    crate::ui_test_support::record_control_response("sort header",&response,ui.clip_rect(),None);
    if response.hovered(){management_master_header_sort_hover(ui,hit);}
    response.clicked()
}

/// Expanded history rows use the same surface, with the nested shipment card
/// as an explicit detail profile. Keep the original paint order: row rule,
/// contents, column rules, then tree connectors.
pub(crate) fn history_row<const N:usize>(
    ui:&mut Ui,id:impl std::hash::Hash,rect:Rect,index:usize,
    widths:&[f32;N],gap:f32,detail:Option<Rect>,
    draw:impl FnOnce(&mut Ui),overlay:impl FnOnce(&mut Ui),
){
    row_scope(ui,id,rect,|row|{
        row.shared_allocate_exact_size(rect.size(),egui::Sense::hover());
        #[cfg(test)]
        crate::ui_test_support::record_highlight_target("history row",rect,row.clip_rect());
        if let Some(block)=detail{
            row.painter().rect_filled(rect,0.0,theme::surface_palette(theme::SurfaceRole::Workspace,theme::VisualState::Normal).fill);
            crate::card::paint_shipment_detail_surface(row,block,theme::surface_palette(theme::SurfaceRole::Panel,theme::VisualState::Normal).fill,false);
        }else{
            paint_management_row_surface(row.painter(),rect,index,false,false);
            paint_management_row_edge(row,rect,None);
        }
        draw(row);
        if detail.is_none(){
            let cells=management_table_cells(rect.min,widths,rect.height(),gap);
            management_table_column_rules(row,body_column_region(rect),&cells,gap);
        }
        overlay(row);
    });
}

/// Identical sort-hover outline for all freight management list headers.
/// The caller supplies the column intersected with the 34pt text area.
fn management_master_header_sort_hover(ui:&Ui,hit:Rect){
    crate::highlight::paint(ui,hit,crate::highlight::Geometry::SortHeader,crate::highlight::Role::Hover);
}


/// Render only the rows intersecting a scroll viewport, while reserving the
/// full logical height and width of the list. This works with BOTH-axis
/// scrolling, unlike a paginated list, and preserves the backing row indices.
///
/// Each caller must render each row at exactly `row_height` with no vertical
/// spacing; widgets/edits must be keyed by stable entity IDs rather than by
/// which row happened to be visible in the current frame.
pub(crate) fn virtual_fixed_rows<R>(
    scroll:egui::ScrollArea,
    ui:&mut Ui,
    content_width:f32,
    row_height:f32,
    total_rows:usize,
    add_visible:impl FnOnce(&mut Ui,std::ops::Range<usize>)->R,
) -> egui::containers::scroll_area::ScrollAreaOutput<R> {
    debug_assert!(row_height>0.0 && row_height.is_finite());
    let output=scroll.show_viewport(ui,move |body,viewport|{
        management_table_row_body(body,content_width);
        crate::ui_layout::geometry::reserve_min_height(body,row_height*total_rows as f32);
        let first=((viewport.top()/row_height).floor().max(0.0) as usize)
            .saturating_sub(1).min(total_rows);
        let last=((viewport.bottom()/row_height).ceil().max(0.0) as usize)
            .saturating_add(1).min(total_rows);
        let top=body.max_rect().top()+first as f32*row_height;
        let visible_rect=egui::Rect::from_min_size(
            egui::pos2(body.max_rect().left(),top),
            egui::vec2(content_width,(last-first) as f32*row_height),
        );
        let visible_rect=crate::ui_layout::geometry::aligned_rect(visible_rect);
        let clip=strict_viewport_clip(body,viewport);
        body.scope_builder(
            egui::UiBuilder::new()
                .id_salt("virtual-fixed-rows")
                .aligned_max_rect(visible_rect),
            |visible|{
                management_table_row_body(visible,content_width);
                visible.restrict_shared_clip(clip);
                visible.skip_ahead_auto_ids(first);
                add_visible(visible,first..last)
            }
        ).inner
    });
    #[cfg(test)]
    {
        crate::ui_test_support::record("row viewport",output.inner_rect);
        // Retain the measured content extent so transient failures can
        // distinguish native scrollbar reservation from card/layout drift.
        crate::ui_test_support::record("row content extent",
            Rect::from_min_size(output.inner_rect.min,output.content_size));
    }
    output
}

/// Fixed-width management tables must reserve horizontal scrollbar space
/// from the first frame whenever the approved columns exceed the available
/// width after the vertical gutter. Otherwise the native scrollbar's
/// previous-frame visibility can change the row viewport height by 10pt.
/// A narrow table reserves both rails deterministically; a fitting table
/// remains vertical-only with its existing conditional scrollbar.
pub(crate) fn management_fixed_table_scroll_area(ui:&Ui,content_width:f32)->egui::ScrollArea{
    use egui::containers::scroll_area::ScrollBarVisibility;
    let data_width=(ui.available_width()-ui.spacing().scroll.allocated_width()).max(1.0);
    let horizontal=content_width>data_width+0.01;
    crate::scrollbar::scroll_area(if horizontal{crate::scrollbar::ScrollAxes::Both}else{crate::scrollbar::ScrollAxes::Vertical}).scroll_bar_visibility(if horizontal{
        ScrollBarVisibility::AlwaysVisible
    }else{
        ScrollBarVisibility::VisibleWhenNeeded
    })
}

/// One measured vertical transition for every fixed-header management table.
///
/// Call with `item_spacing.y == 0` *from the toolbar allocation onward*.
/// This owns the symmetric 12pt toolbar-to-divider breathing room,
/// 1pt divider, 12pt after it, and 36pt sticky header. Screens must
/// not add a separate `add_space` or rely on egui's preceding item spacing.
#[derive(Clone,Copy,Debug)]
pub(crate) struct ManagementTableHeader {
    pub(crate) header_rect:Rect,
    pub(crate) header_content_rect:Rect,
    pub(crate) viewport_width:f32,
    pub(crate) scrollbar_gutter:f32,
    pub(crate) table_width:f32,
}

/// Standard 25pt transition for a toolbar that touches the card cursor.
/// Existing inset panels can consume part of the 12pt pre-divider margin.
pub(crate) fn management_sticky_table_header(
    ui:&mut Ui,min_table_width:f32
)->ManagementTableHeader{
    management_sticky_table_header_with_top_gap(
        ui,min_table_width,theme::SECTION_DIVIDER_GAP
    )
}

/// Pure SSOT conversion: the frame's existing bottom inset is part of the
/// 12pt pre-divider whitespace, not space to add on top of it.
#[cfg(test)]
fn management_remaining_predivider_gap(consumed_bottom_inset:f32)->f32{
    debug_assert!(consumed_bottom_inset.is_finite()&&consumed_bottom_inset>=0.0
        && consumed_bottom_inset<=theme::SECTION_DIVIDER_GAP,
        "toolbar bottom inset must fit inside the standard top gap");
    (theme::SECTION_DIVIDER_GAP-consumed_bottom_inset).max(0.0)
}

fn management_sticky_table_header_with_top_gap(
    ui:&mut Ui,min_table_width:f32,top_gap:f32
)->ManagementTableHeader{
    debug_assert!(ui.spacing().item_spacing.y.abs()<0.01,
        "table toolbar and header must use zero implicit vertical spacing");
    let viewport_width=ui.available_width().max(1.0);
    // One allocation for the full toolbar-to-header separator strip.
    let (_transition,_rule)=crate::ui_primitives::section_divider_with_top_gap(ui,top_gap);
    #[cfg(test)]
    crate::ui_test_support::record("toolbar transition",_transition);
    allocate_management_table_header(ui,viewport_width,min_table_width)
}

/// Bare-header variant for nested or independent lists. The data body can
/// exceed the viewport, but the header itself must remain inside its clip.
fn management_list_table_header(
    ui:&mut Ui,min_table_width:f32
)->ManagementTableHeader{
    let viewport_width=ui.available_rect_before_wrap()
        .intersect(ui.clip_rect()).width().max(1.0);
    allocate_management_table_header(ui,viewport_width,min_table_width)
}

/// Both fixed-header variants share the allocation, data width and rail.
fn allocate_management_table_header(
    ui:&mut Ui,viewport_width:f32,min_table_width:f32
)->ManagementTableHeader{
    let scrollbar_gutter=ui.spacing().scroll.allocated_width();
    allocate_management_table_header_with_gutter(ui,viewport_width,min_table_width,scrollbar_gutter)
}

fn allocate_management_table_header_with_gutter(
    ui:&mut Ui,viewport_width:f32,min_table_width:f32,scrollbar_gutter:f32
)->ManagementTableHeader{
    let table_width=management_table_data_width(
        viewport_width,scrollbar_gutter,min_table_width
    );
    let (header_rect,_)=ui.shared_allocate_exact_size(
        Vec2::new(viewport_width,theme::MANAGEMENT_TABLE_HEADER_HEIGHT),
        Sense::hover()
    );
    // The rightmost scrollbar rail is not another table column. Both the
    // sticky header and virtualized body should use the same data width.
    let header_content_rect=Rect::from_min_max(
        header_rect.min,
        egui::pos2(
            (header_rect.right()-scrollbar_gutter)
                .max(header_rect.left()+1.0),
            header_rect.bottom()
        )
    );
    // Fixed-header contract shared by BOTH approved master tables.
    // Validate real allocated Rects, not just intended token values.
    debug_assert!((header_rect.height()-theme::MANAGEMENT_TABLE_HEADER_HEIGHT).abs()<0.01,
        "management table header must retain the shared 36pt height");
    if header_rect.width()>=scrollbar_gutter+1.0 {
        debug_assert!((header_content_rect.right()+scrollbar_gutter
            -header_rect.right()).abs()<0.01,
            "header's data right edge must exclude the table scrollbar gutter");
    }
    #[cfg(test)]
    crate::ui_test_support::record("table header",header_rect);
    ManagementTableHeader{
        header_rect,header_content_rect,viewport_width,
        scrollbar_gutter,table_width
    }
}

/// A history overview without interactive toolbar controls still has the
/// same fixed-header origin as the assignment master: 36pt toolbar role plus
/// the approved 25pt transition. Reserve those 61pt as ONE separator area,
/// not a phantom interactive toolbar widget with its own implicit spacing.
/// This keeps the first row and the 1pt divider on the master coordinates.
pub(crate) fn management_sticky_table_header_without_toolbar(
    ui:&mut Ui,min_table_width:f32
)->ManagementTableHeader {
    management_sticky_table_header_with_top_gap(
        ui,min_table_width,
        theme::INPUT_HEIGHT+theme::SECTION_DIVIDER_GAP
    )
}

/// Paint a freight master header's background and return its 34pt text area.
/// Shared by assignment, group management and combination history so text,
/// arrow centers and sort hit rects never use the lower 2pt outline.
pub(crate) fn master_header_begin(
    ui:&Ui,header_rect:Rect,header_content_rect:Rect
)->Rect {
    debug_assert!((header_rect.height()-theme::MANAGEMENT_TABLE_HEADER_HEIGHT)
        .abs()<0.01);
    header_begin(ui,header_rect,header_content_rect)
}

/// Read-only embedded management table with the shared fixed-header
/// geometry, scrollbar gutter and virtual fixed-row viewport. Screens provide
/// only their column labels, width policy and already formatted cell values.
pub(crate) fn management_readonly_table(
    ui:&mut Ui,id:&str,headings:&[&str],rows:&[Vec<String>],max_height:f32,
    right_aligned:&[usize],widths_for_available:impl FnOnce(f32)->Vec<f32>,
){
    assert!(!headings.is_empty(),"a management table needs at least one column");
    let original_spacing=management_table_container_style(ui);
    let viewport_width=ui.available_rect_before_wrap()
        .intersect(ui.clip_rect()).width().max(1.0);
    let available_data_width=(viewport_width
        -ui.spacing().scroll.allocated_width()).max(1.0);
    let widths=widths_for_available(available_data_width);
    assert_eq!(headings.len(),widths.len(),
        "management table heading and width counts must match");
    assert!(widths.iter().all(|width|width.is_finite()&&*width>0.0),
        "management table column widths must be finite and positive");
    let minimum_width=column_span(&widths,theme::SPACE_8);
    crate::table::show(ui,crate::table::Header::List(minimum_width),|ui,layout|{

    let row_height=theme::MANAGEMENT_COMPACT_ROW_HEIGHT;
    let mut row_left=None;
    let output=crate::table::fixed_rows(
        ui,crate::table::Viewport{width:layout.table_width,height:max_height},
        id,row_height,rows.len(),
        |body,range|{
            let origin=body.max_rect().min;
            let first=range.start;
            for index in range{
                let values=&rows[index];
                debug_assert_eq!(values.len(),widths.len(),
                    "management table row must match its column count");
                let row_rect=fixed_row_rect(origin,index,first,layout.table_width,row_height);
                row_left.get_or_insert(row_rect.left());
                row_scope(body,index,row_rect,|row|{
                    row.shared_allocate_exact_size(row_rect.size(),Sense::hover());
                    paint_management_row_surface(row.painter(),row_rect,index,false,false);
                    let columns=column_rects(row_rect.min,&widths,row_height,theme::SPACE_8).collect::<Vec<_>>();
                    for (column,(value,cell)) in values.iter().zip(&columns).enumerate(){
                        paint_management_text_cell(row,cell.shrink2(Vec2::new(theme::SPACE_8,0.0)),
                            value,value,typography::ManagementTableCellRole::Text,
                            if right_aligned.contains(&column){egui::Align2::RIGHT_CENTER}else{egui::Align2::LEFT_CENTER},
                            (index,column),false);
                    }
                    management_table_column_rules(row,body_column_region(row_rect),&columns,theme::SPACE_8);
                    paint_management_row_edge(row,row_rect,None);
                    #[cfg(test)]
                    crate::ui_test_support::record("readonly data row",row_rect);
                });
            }
        }
    );
    let x=row_left.unwrap_or(layout.header_rect.left()-output.state.offset.x);
    let columns=column_rects(egui::pos2(x,layout.header_rect.top()),&widths,
        layout.header_rect.height()-theme::MANAGEMENT_TABLE_HEADER_OUTLINE_HEIGHT,theme::SPACE_8).collect::<Vec<_>>();
    crate::table::header_columns(ui,layout.header_rect,layout.header_content_rect,&columns,theme::SPACE_8,|ui,area|{
        for (index,(heading,cell)) in headings.iter().zip(&columns).enumerate(){
            let alignment=if right_aligned.contains(&index){
                crate::table::HeadingAlign::Right{inset:theme::SPACE_8,min_left:None}
            }else{crate::table::HeadingAlign::Left(theme::SPACE_8)};
            let label=typography::management_table_header_galley(ui,heading);
            crate::table::heading(ui,*cell,area,cell.intersect(area),alignment,label,None);
        }
    });
    
            (output.geometry,())
        });

    restore_management_table_style(ui,original_spacing);
}

/// Minimum span excludes trailing space after the last column.
fn column_span(widths:&[f32],gap:f32)->f32{
    widths.iter().sum::<f32>()+widths.len().saturating_sub(1) as f32*gap
}


// Shared text painters and standard table header/column geometry.
/// Named, existing data-cell profiles. Screens supply the complete column
/// rectangle, not pre-inset content geometry.
#[derive(Clone,Copy)]
pub(crate) enum ManagementCellInset {
    Standard,
    LeadingSix,
    SymmetricSix,
}

fn management_data_content(cell:Rect,align:egui::Align2,profile:ManagementCellInset)->Rect{
    if matches!(profile,ManagementCellInset::SymmetricSix){
        cell.shrink2(Vec2::new(theme::MANAGEMENT_TABLE_TEXT_LEADING_INSET,0.0))
    }else if matches!(profile,ManagementCellInset::LeadingSix)&&align==egui::Align2::LEFT_CENTER{
        Rect::from_min_max(
            egui::pos2(cell.left()+theme::MANAGEMENT_TABLE_TEXT_LEADING_INSET,cell.top()),
            egui::pos2(cell.right()-theme::SPACE_8,cell.bottom())
        )
    }else{
        cell.shrink2(Vec2::new(theme::SPACE_8,0.0))
    }
}

/// Ordinary data text: the table owns its content rectangle, and the
/// existing painter retains role, state, clipping and overflow behavior.
pub(crate) fn management_data_cell(
    ui:&Ui,cell:Rect,text:&str,role:typography::ManagementTableCellRole,
    align:egui::Align2,id:impl std::hash::Hash,state:theme::TextState,profile:ManagementCellInset
){
    paint_management_text_cell_with_state(ui,management_data_content(cell,align,profile),
        text,text,role,align,id,false,state);
}

/// Full-cell text that retains the original tooltip text when shortened.
pub(crate) fn management_shortened_data_cell(
    ui:&Ui,cell:Rect,text:&str,full:&str,role:typography::ManagementTableCellRole,
    align:egui::Align2,id:impl std::hash::Hash,profile:ManagementCellInset
){
    paint_management_text_cell(ui,management_data_content(cell,align,profile),
        text,full,role,align,id,text!=full);
}

/// Freight master breadcrumb: use the same inset for fitting and painting.
pub(crate) fn management_category_cell(ui:&Ui,cell:Rect,full_text:&str,id:impl std::hash::Hash){
    let clipped=management_data_content(cell,egui::Align2::LEFT_CENTER,ManagementCellInset::SymmetricSix);
    let value=typography::fit_category_path(ui,full_text,(cell.width()-2.0*theme::MANAGEMENT_TABLE_TEXT_LEADING_INSET).max(0.0),
        typography::CategoryPathFont::FreightTableCell);
    let role=typography::ManagementTableCellRole::Category;
    let painter=ui.painter().with_shared_clip(clipped);
    let (prefix,leaf)=match value.rfind('>'){
        Some(index) if !value[index+1..].trim().is_empty()=>value.split_at(index+1),
        _=>("",value.as_str()),
    };
    let prefix_galley=typography::management_table_cell_galley(
        ui,prefix,typography::ManagementTableCellRole::Muted);
    let leaf_galley=typography::management_table_cell_galley(ui,leaf,role);
    let y=clipped.center().y-prefix_galley.size().y.max(leaf_galley.size().y)/2.0;
    painter.galley(egui::pos2(clipped.left(),y),prefix_galley.clone(),
        theme::text_ink(theme::TextRole::Metadata,theme::TextState::Normal));
    painter.galley(egui::pos2(clipped.left()+prefix_galley.size().x,y),leaf_galley,
        theme::text_ink(theme::TextRole::Label,theme::TextState::Normal));
    let overflow=value!=full_text || text_exceeds_rect(
        typography::management_table_cell_galley(ui,&value,role).size(),clipped.intersect(ui.clip_rect()));
    overflow_region_tooltip(ui,clipped,ui.make_persistent_id(id),overflow,full_text);
}

/// Freight master membership summary. Preserve the existing overflow-only
/// tooltip policy, including the original numbered full list.
pub(crate) fn management_membership_cell(ui:&Ui,cell:Rect,names:&[String],id:impl std::hash::Hash){
    let align=egui::Align2::LEFT_CENTER;
    let content=management_data_content(cell,align,ManagementCellInset::SymmetricSix);
    let preview=group_product_preview(ui,names,(cell.width()-2.0*theme::MANAGEMENT_TABLE_TEXT_LEADING_INSET).max(0.0));
    let full=names.iter().enumerate().map(|(index,name)|format!("{}. {name}",index+1))
        .collect::<Vec<_>>().join("\n");
    let role=if names.is_empty(){typography::ManagementTableCellRole::Muted}
        else{typography::ManagementTableCellRole::Text};
    paint_management_text_cell(ui,content,&preview,if names.is_empty(){&preview}else{&full},
        role,align,id,false);
}

fn group_product_preview(ui:&Ui,names:&[String],available_width:f32)->String{
    if names.is_empty(){return "소속 상품 없음".to_owned();}
    let fits=|value:&str|{
        typography::management_table_cell_galley(
            ui,value,typography::ManagementTableCellRole::Text
        ).size().x<=available_width
    };
    let mut visible=names[0].clone();
    for shown in 1..=names.len(){
        let mut candidate=names[..shown].join(" / ");
        if shown<names.len(){
            candidate.push_str(&format!(" / 외 {}개",names.len()-shown));
        }
        if fits(&candidate){
            visible=candidate;
        }else if shown==1 {
            // Even an unusually long first name cannot hide the remaining
            // member count outside the clipping rectangle.
            let suffix=if names.len()>1 {
                format!(" / 외 {}개",names.len()-1)
            }else{String::new()};
            let mut first=names[0].clone();
            let shortened=loop {
                let option=format!("{first}…{suffix}");
                if fits(&option){break option;}
                if first.pop().is_none(){
                    break if fits(&format!("외 {}개",names.len())) {
                        format!("외 {}개",names.len())
                    }else{String::new()};
                }
            };
            visible=shortened;
            break;
        }else{break;}
    }
    visible
}

/// Full-cell status entry for the existing standard inset and custom ink.
pub(crate) fn management_status_cell(
    ui:&Ui,cell:Rect,text:&str,color:Color32,align:egui::Align2,id:impl std::hash::Hash
){
    paint_management_status_cell(ui,management_data_content(cell,align,ManagementCellInset::Standard),
        text,color,align,id);
}

/// Shared clipped single-line management cell. Callers choose semantic role,
/// alignment and the existing column-specific insets; no business interaction
/// or row identity is owned by the painter.
/// For a deliberately shortened displayed value, preserve the original
/// text only when clipping or the explicit shortening flag warrants it.
/// Ordinary cells pass their display text as full text with shortened=false.
fn paint_management_text_cell(
    ui:&Ui,content:Rect,text:&str,full:&str,role:typography::ManagementTableCellRole,
    align:egui::Align2,id:impl std::hash::Hash,shortened:bool
){
    paint_management_text_cell_with_state(ui,content,text,full,role,align,id,shortened,theme::TextState::Normal);
}

fn paint_management_text_cell_with_state(
    ui:&Ui,content:Rect,text:&str,full:&str,role:typography::ManagementTableCellRole,
    align:egui::Align2,id:impl std::hash::Hash,shortened:bool,state:theme::TextState
){
    let visible=content.intersect(ui.clip_rect());
    if visible.width()<=0.0||visible.height()<=0.0{return;}
    let color=typography::management_table_cell_color_with_state(role,state);
    let galley=typography::management_table_cell_galley_with_state(ui,text,role,state);
    paint_management_caption(ui,content,visible,full,galley,color,align,id,shortened);
}

/// Semantic status labels use the same text size, alignment, clipping and
/// overflow policy as normal cells. Only the supplied status ink changes.
fn paint_management_status_cell(
    ui:&Ui,content:Rect,text:&str,color:Color32,align:egui::Align2,id:impl std::hash::Hash
){
    let visible=content.intersect(ui.clip_rect());
    if !visible.is_positive(){return;}
    let galley=typography::management_control_text_galley(ui,text,color);
    paint_management_caption(ui,content,visible,text,galley,color,align,id,false);
}
fn paint_management_caption(
    ui:&Ui,content:Rect,visible:Rect,full:&str,galley:std::sync::Arc<egui::Galley>,
    color:Color32,align:egui::Align2,id:impl std::hash::Hash,shortened:bool
){
    let x=if align==egui::Align2::RIGHT_CENTER{
        content.right()-galley.size().x
    }else if align==egui::Align2::CENTER_CENTER{
        content.center().x-galley.size().x/2.0
    }else{content.left()};
    let overflow=paint_table_galley(ui,content,x,galley,color);
    overflow_region_tooltip(ui,visible,ui.make_persistent_id(id),
        overflow||shortened,full);
}

/// Shared vertically centered text painting for ordinary and composite cells.
/// The caller owns the horizontal anchor, semantic font and interaction.
pub(crate) fn paint_table_galley(
    ui:&Ui,cell:Rect,x:f32,galley:std::sync::Arc<egui::Galley>,color:Color32
)->bool{
    let visible=cell.intersect(ui.clip_rect());
    let overflow=text_exceeds_rect(galley.size(),visible);
    if visible.width()>0.0&&visible.height()>0.0{
        ui.painter().with_shared_clip(visible).galley(
            egui::pos2(x,cell.center().y-galley.size().y/2.0),galley,color
        );
    }
    overflow
}

// History-specific geometry retains the master and the existing independent
// disclosure, card and action hit targets.
pub(crate) const HISTORY_LOGISTICS_ACTION_WIDTH:f32=112.0;
const DETAIL_ACTIONS_GAP:f32=theme::SPACE_8;
const DETAIL_ACTIONS_WIDTH:f32=2.0*HISTORY_LOGISTICS_ACTION_WIDTH+DETAIL_ACTIONS_GAP+theme::SPACE_4;
const DETAIL_RIGHT_INSET:f32=theme::SPACE_12;
const DETAIL_BLOCK_HEIGHT:f32=theme::ACTION_STANDARD_HEIGHT;
const DETAIL_GROUP_GAP:f32=theme::SPACE_8;

#[derive(Clone,Copy,Debug)]
pub(crate) struct HistoryDetailSpacing { pub(crate) top:f32, pub(crate) bottom:f32 }
impl HistoryDetailSpacing{
    pub(crate) fn symmetric()->Self{Self::for_neighbors(true,true)}
    pub(crate) fn for_neighbors(previous_same:bool,next_same:bool)->Self{
        Self{
            top:if previous_same{DETAIL_GROUP_GAP/2.0}else{DETAIL_GROUP_GAP},
            bottom:if next_same{DETAIL_GROUP_GAP/2.0}else{DETAIL_GROUP_GAP},
        }
    }
}
pub(crate) struct HistoryDetailGeometry{
    pub(crate) branch_x:f32,
    pub(crate) block:Rect,
    pub(crate) actions:Rect,
    pub(crate) cells:[Rect;4],
}
pub(crate) fn history_detail_geometry(row:Rect,first_width:f32,spacing:HistoryDetailSpacing)->HistoryDetailGeometry{
    let left=row.left()+first_width-theme::SPACE_4;
    let width=(row.right()-left-DETAIL_RIGHT_INSET-DETAIL_ACTIONS_WIDTH-DETAIL_ACTIONS_GAP).max(1.0);
    let height=(row.height()-spacing.top-spacing.bottom).max(DETAIL_BLOCK_HEIGHT);
    let block=Rect::from_min_size(egui::pos2(left,row.top()+spacing.top),Vec2::new(width,height));
    let actions=Rect::from_min_max(
        egui::pos2(block.right()+DETAIL_ACTIONS_GAP,block.center().y-theme::ACTION_STANDARD_HEIGHT/2.0),
        egui::pos2(row.right()-DETAIL_RIGHT_INSET,block.center().y+theme::ACTION_STANDARD_HEIGHT/2.0));
    let content=shipment_detail_content(block);
    let recipient=96.0;
    let freight=116.0;
    let tracking=156.0;
    let product=(content.width()-recipient-freight-tracking-3.0*theme::SPACE_8).max(1.0);
    let cells=shipment_detail_cells(block,&[recipient,product,freight,tracking],theme::SPACE_8);
    HistoryDetailGeometry{branch_x:row.left()+first_width-theme::SPACE_12,block,actions,cells}
}
pub(crate) fn history_disclosure_geometry(cell:Rect,row_bottom:f32)->(Rect,Rect,egui::Pos2){
    let center=egui::pos2(cell.left()+11.0,cell.center().y);
    let summary=Rect::from_min_max(egui::pos2(cell.left()+20.0,cell.top()),cell.right_bottom());
    let disclosure=Rect::from_min_max(cell.left_top(),egui::pos2(summary.left(),row_bottom));
    (summary,disclosure,center)
}

fn history_text_overflow(ui:&Ui,rect:Rect,value:&str,role:typography::ManagementTableCellRole)->bool{
    let content=Rect::from_min_max(egui::pos2(rect.left()+theme::MANAGEMENT_TABLE_TEXT_LEADING_INSET,rect.top()),rect.right_bottom());
    crate::ui_primitives::text_exceeds_rect(typography::management_table_cell_galley(ui,value,role).size(),
        content.intersect(ui.clip_rect()))
}
pub(crate) fn history_data_text(ui:&Ui,rect:Rect,value:&str,
    role:typography::ManagementTableCellRole){
    history_data_text_with_state(ui,rect,value,role,false,theme::TextState::Normal);
}
fn history_data_text_with_state(ui:&Ui,rect:Rect,value:&str,
    role:typography::ManagementTableCellRole,right:bool,state:theme::TextState){
    if rect.width()<=0.0{return}
    let color=typography::management_table_cell_color_with_state(role,state);
    let galley=typography::management_table_cell_galley_with_state(ui,value,role,state);
    // Freight table's text columns use a 6pt leading guide; monetary
    // figures keep their 8pt trailing guide for right alignment.
    let inset=if right{theme::SPACE_8}else{theme::MANAGEMENT_TABLE_TEXT_LEADING_INSET};
    let x=if right{
        (rect.right()-inset-galley.size().x).max(rect.left()+inset)
    }else{rect.left()+inset};
    paint_table_galley(ui,rect,x,galley,color);
}
pub(crate) fn history_center_text(ui:&Ui,rect:Rect,value:&str){
    let galley=typography::management_table_cell_galley(
        ui,value,typography::ManagementTableCellRole::Status
    );
    let x=(rect.center().x-galley.size().x/2.0)
        .max(rect.left()+theme::MANAGEMENT_TABLE_TEXT_LEADING_INSET);
    paint_table_galley(ui,rect,x,galley,theme::text_ink(theme::TextRole::Label,theme::TextState::Normal));
}
fn history_caption_text(ui:&Ui,rect:Rect,value:&str){
    let galley=typography::client_table_metadata_galley(ui,value,theme::text_ink(theme::TextRole::Metadata,theme::TextState::Normal));
    paint_table_galley(ui,rect,rect.left()+theme::MANAGEMENT_TABLE_TEXT_LEADING_INSET,galley,theme::text_ink(theme::TextRole::Metadata,theme::TextState::Normal));
}
/// Keep History's existing full-cell hover region and leading-only
/// overflow measurement, independently of the painted anchor.
pub(crate) fn history_data_tooltip(ui:&Ui,rect:Rect,area:Rect,value:&str,
    role:typography::ManagementTableCellRole,id:egui::Id,shortened:bool){
    overflow_region_tooltip(ui,rect.intersect(area),id,
        shortened||history_text_overflow(ui,rect,value,role),value);
}
pub(crate) fn history_amount_cell(ui:&Ui,cell:Rect,area:Rect,total:&str,
    state:theme::TextState,warning:&str,id:egui::Id){
    let role=typography::ManagementTableCellRole::RowTotal;
    if warning.is_empty(){
        history_data_text_with_state(ui,cell,total,role,true,state);
    }else{
        let upper=Rect::from_min_max(cell.min,egui::pos2(cell.right(),cell.center().y));
        let lower=Rect::from_min_max(egui::pos2(cell.left(),cell.center().y),cell.max);
        history_data_text_with_state(ui,upper,total,role,true,state);
        let warning_rect=Rect::from_min_max(
            egui::pos2(lower.left()+theme::MANAGEMENT_TABLE_TEXT_LEADING_INSET,lower.top()),lower.right_bottom()).intersect(area);
        let overflow=text_exceeds_rect(
            typography::client_table_metadata_galley(ui,warning,theme::text_ink(theme::TextRole::Metadata,theme::TextState::Normal)).size(),warning_rect);
        history_caption_text(ui,lower,warning);
        overflow_region_tooltip(ui,lower.intersect(area),id,overflow,warning);
    }
}
pub(crate) fn history_detail_product_text(ui:&Ui,rect:Rect,text:&str)->bool{
    let galley=shipment_detail_product_galley(
        ui,rect.width(),text,theme::text_ink(theme::TextRole::Value,theme::TextState::Normal));
    paint_shipment_detail_products(ui,rect,galley,theme::text_ink(theme::TextRole::Value,theme::TextState::Normal))
}

/// Shared expanded shipment detail geometry for History and Reception.
fn shipment_detail_content(block:Rect)->Rect{
    block.shrink2(Vec2::new(theme::SPACE_12.min(block.width()/2.0),0.0))
}

pub(crate) fn shipment_detail_cells<const N:usize>(block:Rect,widths:&[f32;N],gap:f32)->[Rect;N]{
    let content=shipment_detail_content(block);
    management_table_cells(content.min,widths,content.height(),gap)
}

pub(crate) fn shipment_detail_product_galley(
    ui:&Ui,cell_width:f32,text:&str,ink:Color32
)->std::sync::Arc<egui::Galley>{
    typography::freight_table_wrapped_galley_with_color(
        ui,text,(cell_width-theme::SPACE_12).max(1.0),ink)
}

pub(crate) fn shipment_detail_block_height(text_height:f32)->f32{
    (text_height+2.0*theme::SPACE_4).ceil().max(theme::ACTION_STANDARD_HEIGHT)
}

pub(crate) fn paint_shipment_detail_products(
    ui:&Ui,cell:Rect,galley:std::sync::Arc<egui::Galley>,ink:Color32
)->bool{
    let x=cell.left()+theme::SPACE_12/2.0;
    let pos=egui::pos2(x,cell.center().y-galley.size().y/2.0);
    let overflow=positioned_text_overflow(Rect::from_min_size(pos,galley.size()),
        cell.intersect(ui.clip_rect()),galley.elided);
    paint_table_galley(ui,cell,x,galley,ink);
    overflow
}

/// The three compact columns keep fixed widths; the address gets all spare
/// width. The header, rows and rules share this one layout computation.
pub(crate) fn management_client_column_widths(table_width:f32)->[f32;4]{
    let name=MANAGEMENT_CLIENT_NAME_COLUMN_WIDTH;
    let phone=MANAGEMENT_CLIENT_PHONE_COLUMN_WIDTH;
    let terms=MANAGEMENT_CLIENT_TERMS_COLUMN_WIDTH;
    [name,(table_width-name-phone-terms).max(0.0),phone,terms]
}

pub(crate) fn management_client_column_edges(table_left:f32,table_width:f32)->[f32;3]{
    let [name,address,phone,_]=management_client_column_widths(table_width);
    [
        table_left+name,
        table_left+name+address,
        table_left+name+address+phone
    ]
}

/// Client columns share the EXACT 36pt / 34pt text / 2pt footer band
/// of Freight Assignment. Column widths and 12pt label starts still
/// belong to the client row contract; only the master chrome is reused.
/// The visible data rect excludes the scrollbar, and horizontally scrolled
/// labels move together with the row data rather than with the rail.
pub(crate) fn management_client_header(
    ui:&mut Ui,header:Rect,header_content_rect:Rect,
    table_left:f32,table_width:f32,current_sort:Option<(usize,bool)>
)->Option<usize>{
    management_client_header_with_tags(ui,header,header_content_rect,table_left,table_width,current_sort,false)
}
pub(crate) fn management_client_header_with_tags(
    ui:&mut Ui,header:Rect,header_content_rect:Rect,
    table_left:f32,table_width:f32,current_sort:Option<(usize,bool)>,show_tags:bool
)->Option<usize>{
    let titles=["거래처","주소","전화번호","거래 조건","검색 태그"];
    let tag_width=if show_tags{theme::MANAGEMENT_CLIENT_TAG_COLUMN_WIDTH}else{0.0};
    let base_width=table_width-tag_width;

    let text_row=master_header_begin(
        ui,header,header_content_rect
    );
    let mut column_widths=management_client_column_widths(base_width).to_vec();
    if show_tags{column_widths.push(tag_width);}
    let mut x=table_left;
    let mut selected=None;
    for (i,(title,col_width)) in titles.iter().zip(column_widths).enumerate(){
        let column=Rect::from_min_max(
            egui::pos2(x,text_row.top()),
            egui::pos2(x+col_width,text_row.bottom())
        );
        let visible=column.intersect(text_row);
        if visible.width()>0.0 {
            if i<4 && sort_clicked(ui,visible,("client-management-sort",i)){
                selected=Some(i);
            }
            let text_rect=Rect::from_min_max(
                egui::pos2(column.left()+theme::SPACE_12,text_row.top()),
                egui::pos2(column.right()-theme::SPACE_12,text_row.bottom())
            ).intersect(text_row);
            if text_rect.width()>0.0 {
                let title_galley=typography::management_table_header_galley(ui,title);
                let (arrow,color)=match current_sort{
                    Some((col,false)) if col==i=>("▲",theme::icon_ink(theme::IconRole::SortIndicator,theme::VisualState::Selected)),
                    Some((col,true)) if col==i=>("▼",theme::icon_ink(theme::IconRole::SortIndicator,theme::VisualState::Selected)),
                    _=>("↕",theme::icon_ink(theme::IconRole::SortIndicator,theme::VisualState::Normal))
                };
                let arrow_galley=typography::management_table_header_galley(ui,arrow);
                heading(ui,column,text_row,text_rect,
                    HeadingAlign::Left(theme::SPACE_12),title_galley,(i<4).then_some((arrow_galley,color)));
            }
        }
        x+=col_width;
    }
    let mut edges=management_client_column_edges(table_left,base_width).to_vec();
    if show_tags{edges.push(table_left+base_width);}
    management_master_column_rules(ui,text_row,edges);
    header_finish(ui,header);
    selected
}

fn reception_item_columns(rect: Rect, with_vat:bool) -> [Rect; 3] {
    let qty=if with_vat{theme::RECEPTION_VAT_QUANTITY_WIDTH}else{theme::RECEPTION_ITEMS_QTY_WIDTH};
    let amount=if with_vat{theme::RECEPTION_VAT_MONEY_WIDTH}else{theme::RECEPTION_ITEMS_AMOUNT_MAX_WIDTH};
    let name_right=rect.right()-qty-amount;
    let qty_right=name_right+qty;
    [
        Rect::from_min_max(rect.min,egui::pos2(name_right,rect.bottom())),
        Rect::from_min_max(egui::pos2(name_right,rect.top()),
            egui::pos2(qty_right,rect.bottom())),
        Rect::from_min_max(egui::pos2(qty_right,rect.top()),rect.max),
    ]
}

/// Product text needs equal breathing room on both sides of the blue
/// outline. Header and rows use the same 4pt extra horizontal inset;
/// quantity/amount alignment and highlight geometry remain untouched.
fn reception_item_text_clip(rect:Rect,index:usize)->Rect {
    if index==0 {
        rect.shrink2(egui::vec2(theme::SPACE_4,0.0))
    }else{rect}
}

fn reception_item_layout(ui:&mut Ui,remove_slot:bool,height:f32,with_vat:bool)->(Rect,[Rect;3],f32,Option<Rect>,Option<Rect>){
    let action_width=if remove_slot{theme::RECEPTION_ITEM_REMOVE_WIDTH}else{0.0};
    let minimum=if with_vat{theme::RECEPTION_VAT_TABLE_MIN_WIDTH}else{theme::RECEPTION_ITEMS_MIN_TABLE_WIDTH};
    let width=management_table_data_width(ui.available_width(),0.0,minimum+action_width);
    let (rect,_)=ui.shared_allocate_exact_size(Vec2::new(width,height),Sense::hover());
    let end=rect.right()-action_width;
    let charge_start=end-if with_vat{theme::RECEPTION_VAT_MONEY_WIDTH}else{0.0};
    let vat_start=charge_start-if with_vat{theme::RECEPTION_VAT_COLUMN_WIDTH}else{0.0};
    let columns=reception_item_columns(Rect::from_min_max(rect.min,egui::pos2(vat_start,rect.bottom())),with_vat);
    let bounded=|left,right|Rect::from_min_max(egui::pos2(left,rect.top()),egui::pos2(right,rect.bottom()));
    (rect,columns,action_width,with_vat.then(||bounded(vat_start,charge_start)),with_vat.then(||bounded(charge_start,end)))
}
pub(crate) struct ReceptionItemRowLayout{
    pub(crate) rect:Rect,
    pub(crate) cells:[Rect;3],
    text_clips:[Rect;3],
    pub(crate) remove_hit:Option<Rect>,
    pub(crate) vat:Option<Rect>,
    pub(crate) charge:Option<Rect>,
}
pub(crate) fn reception_item_row_layout(ui:&mut Ui,remove_slot:bool,with_vat:bool)->ReceptionItemRowLayout{
    let (rect,columns,action_width,vat,charge)=reception_item_layout(ui,remove_slot,theme::RECEPTION_ITEMS_ROW_HEIGHT,with_vat);
    let cells=columns.map(|column|crate::highlight::item_cell_rect(column));
    let text_clips=std::array::from_fn(|index|reception_item_text_clip(cells[index].shrink2(egui::vec2(theme::SPACE_4,0.0)),index));
    let remove_hit=remove_slot.then(||Rect::from_center_size(
        egui::pos2(rect.right()-action_width/2.0,rect.center().y),egui::vec2(action_width,28.0)));
    ReceptionItemRowLayout{rect,cells,text_clips,remove_hit,vat,charge}
}

/// Paint an item value from the owner's text clip. The composite supplies
/// only the text, column role and interaction ink.
pub(crate) fn reception_item_value(
    ui:&Ui,geometry:&ReceptionItemRowLayout,index:usize,text:&str,ink_override:Option<Color32>
)->bool{
    let clip=geometry.text_clips[index];
    let color=theme::text_ink(if index==1{theme::TextRole::Label}else{theme::TextRole::Value},theme::TextState::Normal);
    let font=match index{
        1=>typography::data_value_font(typography::DataValueKind::Quantity,typography::DataValueContext::Reception),
        2=>typography::data_value_font(typography::DataValueKind::Money,typography::DataValueContext::Reception),
        _=>egui::FontId::proportional(typography::FONT_RECEPTION_ITEM_TEXT),
    };
    let row_text=if index==1{crate::text_fit::reception_compact_quantity(text)}else{text};
    let visible_product=(index==0).then(||crate::text_fit::cached_reception_product(
        ui,text,(clip.width()-0.5).max(0.0),&font,color));
    let label=visible_product.as_deref().unwrap_or(row_text);
    let ink=ink_override.unwrap_or(color);
    if index==2{return paint_reception_money_value(ui,geometry.cells[index],label,ink);}
    if index==1{
        if let Some(digits)=label.strip_suffix("개"){
            return paint_reception_numeric_text(ui,geometry.cells[index],crate::input::ReceptionNumericCell::Quantity,"개",digits,font,ink);
        }
    }
    paint_editable_cell_text(ui,clip,label,text,font,ink,index!=0,None)
}

fn paint_reception_numeric_text(
    ui:&Ui,cell:Rect,kind:crate::input::ReceptionNumericCell,unit:&str,
    digits:&str,font:egui::FontId,ink:Color32
)->bool{
    let suffix=ui.painter().layout_no_wrap(unit.to_owned(),font.clone(),ink);
    let (numeric,unit_rect)=crate::input::reception_item_numeric_text_slots(cell,kind,suffix.size().x);
    let value=ui.painter().layout_no_wrap(digits.to_owned(),font,ink);
    let overflow=text_exceeds_rect(value.size(),numeric.intersect(ui.clip_rect()));
    let origin=reception_item_value_origin(numeric,value.size(),true);
    ui.painter().with_shared_clip(numeric).galley(origin,value,ink);
    let origin=reception_item_value_origin(unit_rect,suffix.size(),false);
    ui.painter().with_shared_clip(unit_rect).galley(origin,suffix,ink);
    overflow
}

/// One shared item header; remove_slot preserves the action-column footprint.
#[cfg(test)]
pub(crate) fn reception_items_header(ui:&mut Ui,remove_slot:bool)->Rect{
    reception_items_header_with_vat(ui,remove_slot,false,None,false)
}
#[cfg(test)]
fn reception_items_header_with_vat(ui:&mut Ui,remove_slot:bool,with_vat:bool,all:Option<&mut bool>,enabled:bool)->Rect{
    reception_items_header_impl(ui,remove_slot,with_vat,all,enabled,false)
}
fn reception_items_header_impl(ui:&mut Ui,remove_slot:bool,with_vat:bool,all:Option<&mut bool>,enabled:bool,money:bool)->Rect{
    let (rect,columns,_,vat,charge)=reception_item_layout(ui,remove_slot,RECEPTION_ITEMS_HEADER_HEIGHT,with_vat);
    // The reception list has its own approved 32pt compact header, but
    // follows the master's raised header surface and INSIDE bottom band.
    // No extra layout height or clipped 1pt edge is introduced.
    let text_rect=header_begin(ui,rect,rect);
    for (index, label) in ["품목", "수량", if money{"공급가액"}else{"금액"}].iter().enumerate() {
        // Header and value cells use identical text start coordinates.
        let cell = reception_item_text_clip(
            columns[index].shrink2(egui::vec2(theme::SPACE_8, 0.0)),index
        );
        let galley = typography::management_table_header_galley(ui, label);
        // The product header starts at the same LEFT edge as product text;
        // quantity and amount end at the same RIGHT edges as their values.
        let x = if index == 0 {
            cell.left()
        } else {
            cell.right() - galley.size().x
        };
        let text_center_y = text_rect.center().y;
        ui.painter().with_shared_clip(cell).galley(
            egui::pos2(x, text_center_y - galley.size().y / 2.0),
            galley, theme::text_ink(theme::TextRole::Label,theme::TextState::Normal),
        );
    }
    if let Some(cell)=vat{
        let caption=typography::management_table_header_galley(ui,if money{"부가세"}else{"부가세 포함"});
        let has_checkbox=all.is_some();
        let left=if money{cell.right()-theme::SPACE_8-caption.size().x}
            else if has_checkbox{cell.left()+theme::SPACE_4}else{cell.center().x-caption.size().x/2.0};
        ui.painter().with_shared_clip(cell).galley(egui::pos2(left,text_rect.center().y-caption.size().y/2.0),
            caption,theme::text_ink(theme::TextRole::Label,theme::TextState::Normal));
        if let Some(all)=all{
            let hit=Rect::from_min_max(egui::pos2(cell.right()-30.0,cell.top()),cell.max);
            crate::checkbox::management_table_checkbox(ui,hit,text_rect,all,enabled,"reception-vat-select-all")
                .on_hover_text("품목과 운임 전체 선택");
        }
    }
    if let Some(cell)=charge{
        let cell=cell.shrink2(egui::vec2(theme::SPACE_8,0.0));
        let galley=typography::management_table_header_galley(ui,if money{"청구금액"}else{"청구 금액"});
        let origin=reception_item_value_origin(cell,galley.size(),true);
        ui.painter().with_shared_clip(cell).galley(origin,galley,
            theme::text_ink(theme::TextRole::Label,theme::TextState::Normal));
        #[cfg(test)]
        crate::ui_test_support::record_component_geometry("reception charge header",cell,ui.clip_rect(),None);
    }
    header_finish(ui,rect);
    rect
}

fn paint_reception_money_value(ui:&Ui,cell:Rect,label:&str,ink:Color32)->bool{
    let font=typography::data_value_font(typography::DataValueKind::Money,typography::DataValueContext::Reception);
    if let Some(digits)=label.strip_suffix("원"){
        return paint_reception_numeric_text(ui,cell,crate::input::ReceptionNumericCell::Money,"원",digits,font,ink);
    }
    let (clip,text,offset)=if crate::text_fit::reception_pending_money_marker(label){
        // Unknown amounts use the very same trailing digit slot as numbers.
        // The empty won slot stays reserved but does not paint a suffix.
        let unit=ui.painter().layout_no_wrap("원".to_owned(),font.clone(),ink);
        let (numeric,_)=crate::input::reception_item_numeric_text_slots(cell,
            crate::input::ReceptionNumericCell::Money,unit.size().x);
        (numeric,crate::input::RECEPTION_MONEY_PENDING,-typography::DATA_NUMERIC_GLYPH_OFFSET_Y)
    }else{(cell,label,0.0)};
    paint_editable_cell_text(ui,clip,text,text,font,ink,true,Some(offset))
}

pub(crate) fn reception_charge_value(ui:&Ui,cell:Rect,amount:Option<i64>,review:bool){
    let label=amount.map(crate::display_format::display_won)
        .unwrap_or_else(||crate::input::RECEPTION_MONEY_PENDING.to_owned());
    let ink=if review{theme::one_touch_palette().text}
        else{theme::text_ink(theme::TextRole::Value,theme::TextState::Normal)};
    let frame=crate::highlight::item_cell_rect(cell);
    if review{crate::one_touch::background(ui,frame);}
    paint_reception_money_value(ui,frame,&label,ink);
    if review{crate::one_touch::outline(ui,frame);}
    #[cfg(test)]
    crate::ui_test_support::record_component_geometry("reception charge value",
        cell.shrink2(egui::vec2(theme::SPACE_8,0.0)),ui.clip_rect(),None);
}

/// Use the actual laid-out glyph box for all value cells.
/// Product text is left aligned; quantity and amount share a right edge and
/// the exact same vertical midpoint independently of their string length.
fn reception_item_value_origin(cell:Rect,glyphs:Vec2,right:bool)->egui::Pos2 {
    egui::pos2(
        if right {cell.right()-glyphs.x} else {cell.left()},
        cell.center().y-glyphs.y/2.0,
    )
}

/// Semantic labels for management table columns. A screen selects the
/// column role; the shared component owns the displayed header wording.
/// This does not change the underlying product description or column size.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ManagementTableColumnLabel {
    ProductName,
}

impl ManagementTableColumnLabel {
    pub(crate) const fn text(self) -> &'static str {
        match self {
            Self::ProductName => "상품명",
        }
    }
}

#[cfg(test)]
#[test]
fn registry_balances_text_columns_without_widening_actions(){
    let columns=RegistryColumns::balanced_text([240.0,220.0,96.0,108.0],2);
    let widths=columns.widths(1200.0,theme::SPACE_8);
    assert_eq!(widths,[496.0,476.0,96.0,108.0]);
    assert_eq!(columns.widths(500.0,theme::SPACE_8),columns.base);
}

#[cfg(test)]
#[test]
fn registry_redistributes_resolved_widths_and_preserves_fixed_columns(){
    let original=RegistryColumns::balanced_text([240.0,220.0,96.0,108.0],2);
    let revised=RegistryColumns::balanced_text([240.0,220.0,96.0,108.0],2)
        .redistribute_to([0.7,0.8,1.0,1.0],3);
    for available in [500.0,900.0,1200.0,1800.0]{
        let old=original.widths(available,theme::SPACE_8);
        let new=revised.widths(available,theme::SPACE_8);
        assert!((new[0]-old[0]*0.7).abs()<0.01);
        assert!((new[1]-old[1]*0.8).abs()<0.01);
        assert_eq!(new[2],old[2]);
        assert!((new[3]-(old[3]+old[0]*0.3+old[1]*0.2)).abs()<0.01);
        assert!((new.iter().sum::<f32>()-old.iter().sum::<f32>()).abs()<0.01);
    }
}

#[cfg(test)]
#[test]
fn registry_expands_fixed_columns_and_keeps_remainder_positive(){
    let old=RegistryColumns::from([150.0,160.0,150.0,220.0,120.0]);
    let new=RegistryColumns::from([150.0,160.0,150.0,220.0,120.0])
        .redistribute_with_minimum([0.5,1.7,2.0,1.0,1.0],4,48.0);
    for available in [600.0_f32,1100.0,1400.0,1800.0]{
        let effective=available.max(new.minimum_width(theme::SPACE_8));
        let prior=old.widths(effective,theme::SPACE_8);
        let widths=new.widths(available,theme::SPACE_8);
        for (i,scale) in [0.5,1.7,2.0,1.0].into_iter().enumerate(){
            assert!((widths[i]-prior[i]*scale).abs()<0.01);
        }
        assert!(widths[4]>=47.99);
        assert!((widths.iter().sum::<f32>()+4.0*theme::SPACE_8-effective).abs()<0.01);
    }
}

#[cfg(test)]
#[test]
fn registry_uses_compact_rows_without_a_phantom_toolbar(){
    let ctx=crate::ui_test_support::test_context();
    let _=ctx.run(egui::RawInput{
        screen_rect:Some(Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(900.0,500.0))),
        ..Default::default()
    },|ctx|{
        egui::CentralPanel::default().show(ctx,|ui|{
            let top=ui.cursor().top();
            let mut rows=Vec::new();
            let viewport=registry_table(ui,"registry-compact-geometry",
                ["name","action"],[240.0,100.0],160.0,3,|_|false,
                |_,_,_,rect|rows.push(rect));
            assert_eq!(rows.len(),3);
            assert!((viewport.top()-top-theme::MANAGEMENT_TABLE_HEADER_HEIGHT).abs()<=0.5);
            for rect in &rows{
                assert!((rect.height()-theme::PRODUCT_TABLE_ROW_HEIGHT).abs()<=0.5);
            }
            for pair in rows.windows(2){
                assert!((pair[1].top()-pair[0].bottom()).abs()<=0.5);
            }
        });
    });
}

#[cfg(test)]
mod regression_tests;

#[cfg(test)]
mod tag_block_table_tests{
    use super::*;
    #[test]
    fn readonly_tag_blocks_fit_cell_and_keep_fixed_center(){
        let ctx=crate::ui_test_support::test_context();
        let tags=["가상06","테스트거래처06","테스트 납품처 06","UI-SAMPLE-C06"].map(str::to_owned);
        for width in [140.0,800.0]{
            let mut cell=Rect::NOTHING;
            crate::ui_test_support::TRACE.with(|trace|*trace.borrow_mut()=Some(Vec::new()));
            let output=ctx.run(egui::RawInput::default(),|ctx|{
                egui::CentralPanel::default().show(ctx,|ui|{
                    cell=ui.shared_allocate_exact_size(Vec2::new(width,theme::MANAGEMENT_COMPACT_ROW_HEIGHT),Sense::hover()).0;
                    paint_tag_blocks(ui,cell,&tags,"test-table-tags");
                });
            });
            let chips=crate::ui_test_support::TRACE.with(|trace|trace.borrow_mut().take().unwrap());
            assert!(!chips.is_empty());
            for (_,rect) in &chips{
                assert!(cell.contains_rect(*rect));
                assert!((rect.center().y-cell.center().y).abs()<0.5);
                assert!((rect.height()-34.0).abs()<0.5);
            }
            if width==800.0{assert_eq!(chips.len(),tags.len());}
            else{
                assert!(chips.len()<tags.len());
                assert!((1..=tags.len()).any(|n|!crate::ui_test_support::painted_text_rects(&output,&format!("+{n}")).is_empty()));
            }
        }
        assert_eq!(theme::MANAGEMENT_CLIENT_TAG_TABLE_MIN_WIDTH-theme::MANAGEMENT_CLIENT_TAG_COLUMN_WIDTH,
            theme::MANAGEMENT_CLIENT_TABLE_MIN_WIDTH);
    }
}

/// A fixed table cell owns its control geometry and clipping independently of
/// business actions. Focusable controls keep their caller-provided stable ID.
fn control_cell<R>(ui:&mut Ui,id:impl std::hash::Hash,rect:Rect,clip:Rect,
    layout:egui::Layout,enabled:bool,fixed_width:bool,draw:impl FnOnce(&mut Ui)->R)->R{
    let rect=crate::ui_layout::geometry::aligned_rect(rect);
    let mut builder=egui::UiBuilder::new().id_salt(id).aligned_max_rect(rect).layout(layout);
    if !enabled{builder=builder.disabled();}
    ui.scope_builder(builder,|control|{
        control.restrict_shared_clip(clip.intersect(control.clip_rect()));
        if fixed_width{control.apply_shared_width(crate::ui_layout::geometry::CardWidthPolicy::Fixed,rect.width());}
        draw(control)
    }).inner
}
/// Product option selector: the inset slot and dropdown width are one contract.
pub(crate) fn product_variant_cell<R>(ui:&mut Ui,id:impl std::hash::Hash,cell:Rect,row_clip:Rect,
    enabled:bool,draw:impl FnOnce(&mut Ui,f32)->R)->R{
    let rect=cell.shrink2(Vec2::new(theme::SPACE_4,0.0));
    control_cell(ui,id,rect,rect.intersect(row_clip),egui::Layout::left_to_right(Align::Center),
        enabled,false,|control|draw(control,(rect.width()-theme::SPACE_8).max(1.0)))
}
/// Reserve a joined selector's actual painted width plus symmetric grid gutters.
pub(crate) fn joined_choice_cell_min_width(ui: &Ui, labels: [&str; 2]) -> f32 {
    2.0 * (crate::button::joined_choice_segment_width(ui, labels, theme::SPACE_8) + theme::SPACE_4)
}

pub(crate) fn joined_choice_cell(ui: &mut Ui, id: impl std::hash::Hash, cell: Rect, row_clip: Rect,
    choices: &[(&str, bool, bool); 2],
) -> Option<usize> {
    let width = crate::button::joined_choice_segment_width(ui, choices.map(|(label, _, _)| label), theme::SPACE_8);
    let slot = Rect::from_center_size(cell.center(), Vec2::new(width * 2.0, cell.height()));
    let clip = cell.intersect(row_clip);
    control_cell(ui, id, slot, clip, egui::Layout::left_to_right(Align::Center), ui.is_enabled(), true,
        |control| {
            control.spacing_mut().button_padding.x = theme::SPACE_8;
            crate::button::joined_choice_options(control, choices, width, false)
        })
}

/// Worksheet editor reserves its focus border within the full column clip.
pub(crate) fn worksheet_money_cell<R>(ui:&mut Ui,id:impl std::hash::Hash,cell:Rect,row_clip:Rect,
    enabled:bool,draw:impl FnOnce(&mut Ui)->R)->R{
    let (rect,clip)=money_editor_rects(cell,row_clip);
    control_cell(ui,id,rect,clip,egui::Layout::left_to_right(Align::Center),enabled,true,draw)
}
/// Product reference link is centered in its action column.
pub(crate) fn product_link_cell<R>(ui:&mut Ui,id:impl std::hash::Hash,cell:Rect,row_clip:Rect,
    enabled:bool,draw:impl FnOnce(&mut Ui)->R)->R{
    let rect=Rect::from_center_size(cell.center(),Vec2::new(
        (cell.width()-theme::SPACE_8).max(1.0),theme::ACTION_STANDARD_HEIGHT));
    control_cell(ui,id,rect,rect.intersect(row_clip),egui::Layout::left_to_right(Align::Center),
        enabled,false,draw)
}
/// Export history actions retain the full column clip.
pub(crate) fn export_history_action_cell<R>(ui:&mut Ui,id:impl std::hash::Hash,cell:Rect,
    draw:impl FnOnce(&mut Ui)->R)->R{
    let rect=cell.shrink2(Vec2::new(theme::SPACE_8,0.0));
    control_cell(ui,id,rect,cell,egui::Layout::left_to_right(Align::Center),true,false,draw)
}
/// Order-level actions retain their own inset and fixed width.
pub(crate) fn history_order_action_cell<R>(ui:&mut Ui,id:impl std::hash::Hash,cell:Rect,area:Rect,
    draw:impl FnOnce(&mut Ui)->R)->R{
    let rect=cell.shrink2(Vec2::new(theme::SPACE_8,theme::SPACE_4));
    control_cell(ui,id,rect,area.intersect(cell),egui::Layout::left_to_right(Align::Center),true,true,draw)
}
/// Shipment actions use the existing detail geometry and separate hit targets.
pub(crate) fn history_shipment_action_cell<R>(ui:&mut Ui,id:impl std::hash::Hash,geometry:&HistoryDetailGeometry,area:Rect,
    draw:impl FnOnce(&mut Ui)->R)->R{
    let rect=crate::ui_layout::geometry::aligned_rect(geometry.actions);
    // Preserve button edges within the row gutter, without expanding the hit area.
    let clip=rect.expand2(Vec2::new(theme::SPACE_4,theme::SPACE_2)).intersect(area);
    control_cell(ui,id,rect,clip,egui::Layout::left_to_right(Align::Center),true,false,draw)
}

/// Freight assignment master: 34pt dropdown centered in the 42pt row;
/// the entire column remains the clip, not the narrower dropdown.
pub(crate) fn freight_selector_cell<R>(ui:&mut Ui,cell:Rect,id:impl std::hash::Hash,enabled:bool,
    draw:impl FnOnce(&mut Ui,f32)->R)->R{
    let rect=crate::ui_layout::geometry::aligned_rect(Rect::from_min_size(
        egui::pos2(cell.left()+theme::SPACE_4,cell.top()+
            (theme::FREIGHT_ASSIGNMENT_ROW_HEIGHT-theme::ACTION_STANDARD_HEIGHT)/2.0),
        Vec2::new(cell.width()-theme::SPACE_8,theme::ACTION_STANDARD_HEIGHT)));
    let clip=cell.intersect(ui.clip_rect());
    control_cell(ui,id,rect,clip,egui::Layout::left_to_right(Align::Min),enabled,true,
        |control|draw(control,rect.width()))
}
/// Preserve the inset action slot and its legacy two-button alignment.
pub(crate) fn freight_settings_cell<R>(ui:&mut Ui,cell:Rect,id:impl std::hash::Hash,
    draw:impl FnOnce(&mut Ui)->R)->R{
    let rect=crate::ui_layout::geometry::aligned_rect(cell.shrink2(Vec2::new(theme::SPACE_12,0.0)));
    let clip=rect.intersect(ui.clip_rect());
    let layout=egui::Layout::left_to_right(Align::Center).with_main_justify(true);
    control_cell(ui,id,rect,clip,layout,true,true,draw)
}

/// Actual visible column ends at the midpoint between content cells.
fn registry_grid_column(cells:&[Rect],index:usize)->Rect{
    let cell=cells[index];
    let left=if index==0{cell.left()}else{(cells[index-1].right()+cell.left())*0.5};
    let right=if index+1==cells.len(){cell.right()}else{(cell.right()+cells[index+1].left())*0.5};
    Rect::from_min_max(egui::pos2(left,cell.top()),egui::pos2(right,cell.bottom()))
}
/// Frame-local table highlights are painted after the structural grid and
/// perimeter, on the original clipped layer (not a foreground overlay).
#[derive(Default)]
pub(crate) struct RegistryInputHighlights{
    cells:Vec<(egui::Painter,Rect,egui::Id,bool)>,
}
impl RegistryInputHighlights{
    pub(crate) fn paint_registry_inputs(self,ctx:&egui::Context,viewport:Rect){
        if self.cells.is_empty(){return;}
        // Match Response::has_focus at paint time: the window must have
        // keyboard focus, and the final widget focus can change during a row.
        let focused=if ctx.input(|input|input.focused){ctx.memory(|memory|memory.focused())}else{None};
        let pointer=ctx.input(|input|input.pointer.hover_pos());
        for (painter,rect,id,hovered) in self.cells{
            // A scroll's final inner_rect may differ from its provisional
            // child clip while native rails settle. Keep the full cell
            // outline, but never paint it into a rail or outside the viewport.
            let clip=rect.intersect(painter.clip_rect()).intersect(viewport);
            if !clip.is_positive(){continue;}
            let painter=painter.with_shared_clip(clip);
            let hovered=hovered&&pointer.is_some_and(|pos|clip.contains(pos));
            if let Some(role)=(crate::highlight::States{
                focused:focused==Some(id),hovered,..Default::default()
            }).resolve(){
                crate::highlight::paint_outline(&painter,rect,crate::highlight::Geometry::TableRow,role);
            }
        }
    }
}
/// The direct editor, hit target and square highlight occupy the full visible
/// grid column. Text padding remains independent of the cell perimeter.
pub(crate) fn registry_edit_cell(ui:&mut Ui,cells:&[Rect],index:usize,id:impl std::hash::Hash,
    highlights:&mut RegistryInputHighlights,draw:impl FnOnce(&mut Ui,f32,egui::Margin)->egui::Response)->egui::Response{
    let cell=cells[index];
    let column=registry_grid_column(cells,index);
    let rect=crate::ui_layout::geometry::aligned_rect(column);
    let clip=ui.clip_rect().intersect(rect);
    let margin=typography::registry_input_text_margin(
        (cell.left()-column.left()).round() as i8,(column.right()-cell.right()).round() as i8);
    #[cfg(test)]
    crate::ui_test_support::record_component_geometry("registry input cell",cell,ui.clip_rect(),None);
    let enabled=ui.is_enabled();
    let response=control_cell(ui,id,rect,clip,egui::Layout::left_to_right(Align::Center),enabled,true,
        |editor|draw(editor,rect.width(),margin));
    if response.enabled()&&clip.is_positive(){
        highlights.cells.push((ui.painter().with_shared_clip(clip),rect,response.id,response.hovered()));
    }
    response
}
// The worksheet's browse and edit modes use one trailing guide.
// Retain the full-column paint clip (including the focused editor border).
const WORKSHEET_MONEY_TRAILING_INSET:f32=theme::SPACE_8;
const WORKSHEET_MONEY_EDITOR_INSET:f32=theme::SPACE_4/2.0;
pub(crate) fn worksheet_money_text(ui:&Ui,rect:Rect,text:&str,state:theme::TextState){
    ui.painter().with_shared_clip(rect.intersect(ui.clip_rect())).text(
        egui::pos2(rect.right()-WORKSHEET_MONEY_TRAILING_INSET,rect.center().y),
        egui::Align2::RIGHT_CENTER,text,
        typography::management_table_money_font(),
        typography::management_table_cell_color_with_state(typography::ManagementTableCellRole::Money,state)
    );
}
/// Numeric readouts reserve the same trailing won anchor for every digit count.
pub(crate) fn worksheet_money_amount(ui:&Ui,rect:Rect,value:Option<i64>,state:theme::TextState){
    let painter=ui.painter().with_shared_clip(rect.intersect(ui.clip_rect()));
    let font=typography::management_table_money_font();
    let ink=typography::management_table_cell_color_with_state(typography::ManagementTableCellRole::Money,state);
    let unit=painter.layout_no_wrap("원".to_owned(),font.clone(),ink);
    let unit_left=crate::input::money_unit_left(rect.right(),WORKSHEET_MONEY_TRAILING_INSET,unit.size().x);
    let number=value.map(crate::display_format::display_money_number).unwrap_or_else(||crate::input::RECEPTION_MONEY_PENDING.to_owned());
    painter.text(
        egui::pos2(unit_left-crate::input::RECEPTION_MONEY_UNIT_GAP,rect.center().y),
        egui::Align2::RIGHT_CENTER,number,font,ink);
    if value.is_some(){
        painter.galley(egui::pos2(unit_left,rect.center().y-unit.size().y/2.0),unit,ink);
    }
}
pub(crate) fn worksheet_money_field(ui:&mut Ui,value:&mut String)->egui::Response{
    crate::input::money_field_with_unit(ui,value,true,"원",
        WORKSHEET_MONEY_TRAILING_INSET-WORKSHEET_MONEY_EDITOR_INSET,typography::DataValueContext::Table)
}
/// Both money worksheets own one centered field, up to 132×36pt, independent of
/// the table column width and native text measurement. Retain the approved
/// product price column and trailing guide; wider freight columns add equal
/// free space on both sides. The viewport may clip only the visible cell.
pub(crate) fn money_editor_rects(cell:Rect,scroll_clip:Rect)->(Rect,Rect){
    let width=(cell.width()-2.0*WORKSHEET_MONEY_EDITOR_INSET)
        .min(theme::WORKSHEET_MONEY_EDITOR_WIDTH).max(1.0);
    let rect=crate::ui_layout::geometry::aligned_rect(Rect::from_center_size(
        cell.center(),Vec2::new(width,theme::INPUT_HEIGHT)));
    (rect,cell.intersect(scroll_clip))
}

#[cfg(test)]
mod freight_membership_preview_tests{
    use super::*;

    #[test]
    fn rate_summary_uses_real_font_width_and_reports_hidden_count(){
        let ctx=egui::Context::default();
        typography::install(&ctx);
        let mut output=None;
        let mut input=egui::RawInput::default();
        input.screen_rect=Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,egui::vec2(1250.0,800.0)
        ));
        let _=ctx.run(input,|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                let names=vec![
                    "709 민판".to_owned(),
                    "GT-1 보면대".to_owned(),
                    "IS 자바라 모델".to_owned(),
                    "SS 일반".to_owned()
                ];
                output=Some((
                    group_product_preview(ui,&names,1000.0),
                    group_product_preview(ui,&names,200.0),
                    group_product_preview(ui,&[],500.0)
                ));
            });
        });
        let (wide,narrow,empty)=output.expect("preview measured");
        assert!(wide.contains("709 민판"));
        assert!(wide.contains("SS 일반"));
        assert!(!wide.contains("외 "));
        assert!(narrow.contains("709 민판"));
        assert!(narrow.contains("외 "));
        assert_eq!(empty,"소속 상품 없음");
    }

    #[test]
    fn overlong_first_product_keeps_remaining_count_inside_cell(){
        let ctx=egui::Context::default();
        typography::install(&ctx);
        let mut result=None;
        let mut input=egui::RawInput::default();
        input.screen_rect=Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,egui::vec2(1250.0,800.0)
        ));
        let _=ctx.run(input,|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                let names=vec![
                    "매우긴상품이름".repeat(30),
                    "GT-1".to_owned(),
                    "709".to_owned(),
                ];
                let preview=group_product_preview(ui,&names,220.0);
                let measured=typography::management_table_cell_galley(
                    ui,&preview,typography::ManagementTableCellRole::Text
                ).size().x;
                result=Some((preview,measured));
            });
        });
        let (preview,measured)=result.expect("preview measured");
        assert!(preview.contains("외 2개"),"{preview}");
        assert!(measured<=220.0,"{preview} exceeds 220pt: {measured}");
    }

}
