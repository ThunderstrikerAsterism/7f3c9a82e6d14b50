//! Device-pixel alignment for paint only. Never use these results for UI allocation,
//! hit testing, clipping, or logical layout. Native OS coordinates are separate.
use eframe::egui::{self,Color32,CornerRadius,Painter,Rect,Stroke};

/// Align image sampling to device pixels without changing its layout or hit box.
pub(crate) fn paint_device_aligned_image(ui:&egui::Ui,id:egui::TextureId,rect:Rect,uv:Rect,tint:Color32){
    let paint_rect=snap_paint_rect(rect,ui.ctx().pixels_per_point());
    ui.painter().image(id,paint_rect.0,uv,tint);
}

/// Paint-only rectangle in egui points, snapped to the device grid.
/// No production accessor, Deref or conversion into logical Rect.
#[derive(Clone,Copy,Debug)]
pub(crate) struct PaintRect(Rect);

impl PaintRect {
    pub(crate) fn fill(self,painter:&Painter,radius:impl Into<CornerRadius>,color:Color32){
        painter.rect_filled(self.0,radius,color);
    }
    pub(crate) fn edge_rule(self,logical_width:f32,inset:f32,ppp:f32,at_bottom:bool)->Self{
        let rect=self.0;
        // All endpoints remain on the device grid, even when an inset
        // or a constrained surface has a fractional logical extent.
        let snap=|v|snap_paint_coordinate(v,ppp);
        let height=paint_stroke_width(logical_width,ppp).min(rect.height().max(0.0));
        let inset=inset.clamp(0.0,rect.width().max(0.0)*0.5);
        let left=snap(rect.left()+inset).clamp(rect.left(),rect.right());
        let right=snap(rect.right()-inset).clamp(left,rect.right());
        let top=if at_bottom {rect.bottom()-height}else{rect.top()};
        Self(Rect::from_min_max(
            egui::pos2(left,snap(top).clamp(rect.top(),rect.bottom())),
            egui::pos2(right,snap(top+height).clamp(rect.top(),rect.bottom()))
        ))
    }
    pub(crate) fn toolbar_rule(self,title_height:f32,logical_width:f32,inset:f32,ppp:f32)->Self{
        let rect=self.0;
        let top=snap_paint_coordinate(rect.top()+title_height,ppp)
            .clamp(rect.top(),rect.bottom());
        // Give edge_rule the remaining paint bounds, not a logical-width
        // slice. At 150% a 1pt rule rounds to 2px; a 1pt slice incorrectly
        // truncates that to 1.5px and reintroduces anti-aliasing.
        Self(Rect::from_min_max(
            egui::pos2(rect.left(),top),
            egui::pos2(rect.right(),rect.bottom())
        )).edge_rule(logical_width,inset,ppp,false)
    }
    pub(crate) fn finish_frame(self,painter:&Painter,ppp:f32,toolbar_bottom:f32,divider_x:Option<f32>,
        divider_width:f32,frame_width:f32,radius:impl Into<CornerRadius>,color:Color32){
        let rect=self.0;
        let snap=|v:f32|snap_paint_coordinate(v,ppp);
        let line_width=paint_stroke_width(divider_width,ppp);
        let outer_width=paint_stroke_width(frame_width,ppp);
        let inset=outer_width.max(line_width);
        let left=snap(rect.left()+inset);
        let right=snap(rect.right()-inset);
        let top=snap(rect.top()+inset);
        let bottom=snap(rect.bottom()-inset);
        if right>left && bottom>top {
            if toolbar_bottom>rect.top() &&
                toolbar_bottom<rect.bottom() {
                let y=snap(toolbar_bottom-line_width/2.0)
                    .clamp(top,(bottom-line_width).max(top));
                painter.rect_filled(
                    Rect::from_min_max(
                        egui::pos2(left,y),egui::pos2(right,y+line_width)
                    ),0.0,color
                );
            }
            if let Some(divider_x)=divider_x {
                let x=snap(divider_x-line_width/2.0)
                    .clamp(left,(right-line_width).max(left));
                painter.rect_filled(
                    Rect::from_min_max(
                        egui::pos2(x,top),egui::pos2(x+line_width,bottom)
                    ),0.0,color
                );
            }
        }
        painter.rect_stroke(
            rect,radius,
            Stroke::new(outer_width,color),
            egui::StrokeKind::Inside
        );
    }
    #[cfg(test)]
    pub(crate) fn test_rect(self)->Rect { self.0 }
}

fn paint_scale(pixels_per_point:f32)->f32 {
    pixels_per_point.max(1.0)
}

/// Round a coordinate onto the physical pixel grid, in egui points.
fn snap_paint_coordinate(value:f32,pixels_per_point:f32)->f32 {
    let scale=paint_scale(pixels_per_point);
    (value*scale).round()/scale
}

/// Round absolute paint edges, not the logical allocation.
pub(crate) fn snap_paint_rect(rect:Rect,pixels_per_point:f32)->PaintRect {
    let snap=|v|snap_paint_coordinate(v,pixels_per_point);
    PaintRect(Rect::from_min_max(
        egui::pos2(snap(rect.left()),snap(rect.top())),
        egui::pos2(snap(rect.right()),snap(rect.bottom()))
    ))
}

/// Native window edge: exactly one device pixel, with no logical
/// layout conversion or allocation. Preserve the incoming viewport bounds.
pub(crate) fn paint_physical_pixel_outline(painter:&Painter,rect:Rect,color:Color32){
    let stroke=Stroke::new(1.0/painter.ctx().pixels_per_point(),color);
    painter.rect_stroke(rect,CornerRadius::same(0),stroke,egui::StrokeKind::Inside);
}

/// Preserve at least one physical pixel for an ornamental stroke.
fn paint_stroke_width(width:f32,pixels_per_point:f32)->f32 {
    let scale=paint_scale(pixels_per_point);
    (width*scale).round().max(1.0)/scale
}

/// Center a filled axis line in the gutter with equal integer-pixel margins.
/// Keep all hit targets and pane boundaries in the original logical rect.
pub(crate) fn centered_paint_axis_rect(rect:Rect,vertical:bool,logical_width:f32,pixels_per_point:f32)->PaintRect {
    let scale=paint_scale(pixels_per_point);
    let (low,high)=if vertical {(rect.left(),rect.right())}else{(rect.top(),rect.bottom())};
    let start_px=(low*scale).round() as i32;
    let end_px=(high*scale).round() as i32;
    let span_px=(end_px-start_px).max(1);
    let mut width_px=((logical_width*scale).round() as i32).clamp(1,span_px);
    if (span_px-width_px)%2!=0 {
        width_px+=if width_px<span_px {1}else{-1};
    }
    let start=start_px+(span_px-width_px)/2;
    let end=start+width_px;
    let snap=|v|snap_paint_coordinate(v,scale);
    PaintRect(if vertical {
        Rect::from_min_max(
            egui::pos2(start as f32/scale,snap(rect.top())),
            egui::pos2(end as f32/scale,snap(rect.bottom()))
        )
    } else {
        Rect::from_min_max(
            egui::pos2(snap(rect.left()),start as f32/scale),
            egui::pos2(snap(rect.right()),end as f32/scale)
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn paint_rect_has_no_implicit_layout_conversion(){
        {
            trait NoInto<A>{fn check(){}}
            impl<T> NoInto<()> for T {}
            impl<T:Into<Rect>> NoInto<u8> for T {}
            let _=<PaintRect as NoInto<_>>::check;
        }
        {
            trait NoDeref<A>{fn check(){}}
            impl<T> NoDeref<()> for T {}
            impl<T:std::ops::Deref<Target=Rect>> NoDeref<u8> for T {}
            let _=<PaintRect as NoDeref<_>>::check;
        }
        {
            trait NoAsRef<A>{fn check(){}}
            impl<T> NoAsRef<()> for T {}
            impl<T:AsRef<Rect>> NoAsRef<u8> for T {}
            let _=<PaintRect as NoAsRef<_>>::check;
        }
    }
    #[test]
    fn modal_rules_keep_full_integer_pixel_thickness_and_bounds(){
        // Real modal tokens, plus fractional insets and constrained bounds.
        let logical=Rect::from_min_max(egui::pos2(19.25,17.25),egui::pos2(901.75,220.25));
        for scale in [1.0_f32,1.25,1.5,1.75,2.0] {
            let surface=snap_paint_rect(logical,scale);
            let bounds=surface.test_rect();
            let on_grid=|v:f32| (v*scale-(v*scale).round()).abs()<0.001;
            let expected_px=scale.round().max(1.0);
            for inset in [12.0,12.3] {
                for rule in [
                    surface.edge_rule(1.0,inset,scale,false),
                    surface.edge_rule(1.0,inset,scale,true),
                    surface.toolbar_rule(56.0,1.0,inset,scale),
                ] {
                    let rect=rule.test_rect();
                    assert!((rect.height()*scale-expected_px).abs()<0.001,
                        "truncated rule at {scale}: {:?}",rect);
                    for edge in [rect.left(),rect.right(),rect.top(),rect.bottom()] {
                        assert!(on_grid(edge),"fractional rule edge at {scale}: {edge}");
                    }
                    assert!(bounds.contains_rect(rect));
                }
            }
            // A toolbar at the end of a constrained surface must not spill.
            let tiny=surface.toolbar_rule(bounds.height(),1.0,12.0,scale).test_rect();
            assert_eq!(tiny.top(),bounds.bottom());
            assert_eq!(tiny.bottom(),bounds.bottom());
        }
    }
    #[test]
    fn paint_grid_preserves_half_pixel_bound_and_center_parity(){
        let rect=Rect::from_min_max(egui::pos2(5.25,7.25),egui::pos2(11.25,39.25));
        for scale in [1.0_f32,1.25,1.5,1.75,2.0] {
            let snapped=snap_paint_rect(rect,scale).test_rect();
            assert!((snapped.left()-rect.left()).abs()<=0.5/scale+0.0001);
            assert!((snapped.bottom()-rect.bottom()).abs()<=0.5/scale+0.0001);
            let width=paint_stroke_width(1.0,scale);
            assert!(width*scale>=1.0-0.0001);
            for vertical in [true,false] {
                let line=centered_paint_axis_rect(rect,vertical,2.0,scale).test_rect();
                let a=if vertical {line.left()-snapped.left()}else{line.top()-snapped.top()};
                let b=if vertical {snapped.right()-line.right()}else{snapped.bottom()-line.bottom()};
                assert!((a-b).abs()<0.0001);
            }
        }
    }
}
