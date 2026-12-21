//! Shared test-only geometry trace and egui context; no dependency on composite tests.
use eframe::egui::{self,Rect};
use std::cell::RefCell;
use crate::{theme,typography};
pub(crate) fn test_context()->egui::Context {
    let ctx=egui::Context::default();
    theme::install(&ctx);
    typography::install(&ctx);
    ctx
}


pub(crate) type Sample=(&'static str,Rect);
thread_local!{
    pub(crate) static TRACE:RefCell<Option<Vec<Sample>>>=RefCell::new(None);
}
pub(crate) fn record(name:&'static str,rect:Rect){
    TRACE.with(|trace|{if let Some(samples)=trace.borrow_mut().as_mut(){samples.push((name,rect));}});
}

/// Source-contract helper for the repository's top-level test-module style.
/// Preserve production code both before and after each test module; inline
/// geometry probes are not module boundaries. This is a lexical convention,
/// not a Rust parser: a top-level module must close with an unindented brace.
pub(crate) fn production_source_for_contract(file:&str)->String {
    let mut lines=file.split_inclusive('\n').peekable();
    let mut result=String::with_capacity(file.len());
    while let Some(line)=lines.next(){
        if line.trim_end()=="#[cfg(test)]" &&
            lines.peek().is_some_and(|next|next.starts_with("mod ")){
            let declaration=lines.next().unwrap();
            // External regression modules contain no production code here.
            if declaration.trim_end().ends_with(';'){continue;}
            assert!(declaration.trim_end().ends_with('{'),
                "unsupported source-contract test module declaration: {declaration}");
            assert!(lines.by_ref().any(|line|line.trim_end()=="}"),
                "unterminated source-contract test module: {declaration}");
            continue;
        }
        result.push_str(line);
    }
    result
}

pub(crate) fn assert_layout_rects_invariant(
    before:&[(&str,Rect)],after:&[(&str,Rect)]
){
    assert_eq!(before.len(),after.len(),"protected layout slot count changed");
    for ((name,a),(other,b)) in before.iter().zip(after){
        assert_eq!(name,other,"protected layout slot identity changed");
        for (edge,x,y) in [
            ("left",a.left(),b.left()),("top",a.top(),b.top()),
            ("right",a.right(),b.right()),("bottom",a.bottom(),b.bottom())
        ]{
            assert!((x-y).abs()<=0.5,
                "layout drift {name}.{edge}: {x} -> {y}");
        }
    }
}


 
/// Geometry assertions use the actual allocated frame and widget Rects, not
/// a second copy of the layout formula. Insets are [left, top, right, bottom]
/// and may include explicitly approved policy slack.
pub(crate) fn assert_geometry_value(role:&str,edge:&str,actual:f32,expected:f32,tolerance:f32){
    assert!(actual.is_finite() && expected.is_finite() &&
        (actual-expected).abs()<=tolerance,
        "{role}: {edge} actual={actual:.2}pt expected={expected:.2}pt tolerance={tolerance:.2}pt");
}
pub(crate) fn card_content_insets(card:Rect,content:Rect)->[f32;4]{
    [content.left()-card.left(),content.top()-card.top(),
        card.right()-content.right(),card.bottom()-content.bottom()]
}
pub(crate) fn assert_card_content_insets(
    role:&str,card:Rect,content:Rect,expected:[f32;4],tolerance:f32
){
    assert!(card.is_positive()&&content.is_positive(),"{role}: invalid Rects: {card:?}, {content:?}");
    for ((edge,actual),expected) in ["left","top","right","bottom"].into_iter()
        .zip(card_content_insets(card,content)).zip(expected){
        assert!(actual>=-tolerance,"{role}: content exceeds {edge} edge: {actual}pt");
        assert_geometry_value(role,edge,actual,expected,tolerance);
    }
}
pub(crate) fn assert_rect_geometry(role:&str,actual:Rect,expected:Rect,tolerance:f32){
    for (edge,a,b) in [
        ("left",actual.left(),expected.left()),("top",actual.top(),expected.top()),
        ("right",actual.right(),expected.right()),("bottom",actual.bottom(),expected.bottom())
    ]{
        assert_geometry_value(role,edge,a,b,tolerance);
    }
}


 
/// Actual text paint and effective clipping, shared by control regressions.
pub(crate) fn painted_text_rects(output:&egui::FullOutput,label:&str)->Vec<(Rect,Rect)>{
    fn visit(shape:&egui::Shape,clip:Rect,label:&str,out:&mut Vec<(Rect,Rect)>){
        match shape{
            egui::Shape::Text(text) if text.galley.text()==label=>
                out.push((text.galley.rect.translate(text.pos.to_vec2()),clip)),
            egui::Shape::Vec(shapes)=>for shape in shapes{visit(shape,clip,label,out);},
            _=>{}
        }
    }
    let mut out=Vec::new();
    for shape in &output.shapes{visit(&shape.shape,shape.clip_rect,label,&mut out);}
    out
}
/// Inspect actual egui paint commands, including partially or fully clipped
/// diagnostic text. The orange line can remain visible when its label is clipped.
pub(crate) fn assert_no_unaligned(output:&egui::FullOutput,case:&str){
    assert_unaligned_warnings_empty(&painted_text_rects(output,"Unaligned"),case);
}
fn assert_unaligned_warnings_empty(warnings:&[(Rect,Rect)],case:&str){
    assert!(warnings.is_empty(),"{case}: egui Unaligned warning(s): {} (text rect, clip rect) {:?}",
        warnings.len(),warnings);
}
pub(crate) fn enable_unaligned_diagnostics(ctx:&egui::Context){
    #[cfg(debug_assertions)]
    ctx.style_mut(|style|style.debug.show_unaligned=true);
    #[cfg(not(debug_assertions))]
    {
        let _=ctx;
        panic!("Unaligned audit requires a debug test build");
    }
}

#[cfg(test)]
mod unaligned_detector_tests{
    use super::*;
    #[test]
    fn native_egui_warning_is_detected_and_aligned_control_is_clean(){
        for malformed in [false,true]{
            let ctx=test_context();
            enable_unaligned_diagnostics(&ctx);
            let output=ctx.run(egui::RawInput{
                screen_rect:Some(Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(500.0,300.0))),
                ..Default::default()
            },|ctx|{
                egui::CentralPanel::default().show(ctx,|ui|{
                    let bounds=Rect::from_min_max(egui::pos2(40.0,40.0),egui::pos2(180.0,100.0));
                    let mut child=ui.new_child(egui::UiBuilder::new().id_salt("unaligned-control").max_rect(bounds));
                    child.expand_to_include_rect(bounds);
                    let bottom=if malformed{100.01}else{100.0};
                    child.expand_to_include_y(bottom);
                    assert_eq!(child.min_rect().bottom(),bottom);
                });
            });
            let warnings=painted_text_rects(&output,"Unaligned");
            if malformed{
                assert!(!warnings.is_empty(),"positive control failed to emit native egui warning");
                let result=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||assert_no_unaligned(&output,"positive control")));
                assert!(result.is_err(),"detector accepted native warning");
            }else{
                assert_no_unaligned(&output,"aligned control");
            }
        }
    }
}

pub(crate) fn assert_rect_inside(role:&str,inner:Rect,outer:Rect,tolerance:f32){
    assert!(inner.is_positive()&&outer.is_positive(),"{role}: invalid rectangles");
    assert!(inner.left()>=outer.left()-tolerance&&inner.right()<=outer.right()+tolerance
        &&inner.top()>=outer.top()-tolerance&&inner.bottom()<=outer.bottom()+tolerance,
        "{role}: {inner:?} escapes {outer:?}");
}
/// Inspect the ordered paint stream, not merely a widget's allocated Rect.
#[derive(Clone,Copy)]
enum CaptionPaint {
    Text{rect:Rect,clip:Rect,elided:bool},
    OpaqueRect(Rect),
    OpaqueTriangle([egui::Pos2;3],Rect),
    OtherText(Rect),
}
// Approximate convex opaque fills from the inside, never from their bounding
// box. Every emitted rectangle lies in the actual fill. This is a conservative
// paint-command check, not pixel rasterization.
fn convex_fill_strips(bounds:Rect,clip:Rect,
    span:impl Fn(f32)->Option<(f32,f32)>,out:&mut Vec<CaptionPaint>
){
    let visible=bounds.intersect(clip);
    if !visible.is_positive(){return;}
    let bands=(visible.height()/4.0).ceil().clamp(1.0,128.0) as usize;
    for band in 0..bands{
        let top=visible.top()+visible.height()*band as f32/bands as f32;
        let bottom=visible.top()+visible.height()*(band+1) as f32/bands as f32;
        let (Some((l0,r0)),Some((l1,r1)))=(span(top),span(bottom)) else{continue};
        // Convexity guarantees that the four corners and interior are filled.
        let solid=Rect::from_min_max(egui::pos2(l0.max(l1),top),
            egui::pos2(r0.min(r1),bottom)).intersect(clip);
        if solid.is_positive(){out.push(CaptionPaint::OpaqueRect(solid));}
    }
}
fn ellipse_fill_strips(center:egui::Pos2,radius:egui::Vec2,clip:Rect,out:&mut Vec<CaptionPaint>){
    if radius.x<=0.0||radius.y<=0.0{return;}
    convex_fill_strips(Rect::from_center_size(center,radius*2.0),clip,|y|{
        let dy=(y-center.y)/radius.y;
        let dx=radius.x*(1.0-dy*dy).max(0.0).sqrt();
        Some((center.x-dx,center.x+dx))
    },out);
}
fn convex_path_fill_strips(points:&[egui::Pos2],clip:Rect,out:&mut Vec<CaptionPaint>){
    if points.len()<3{return;}
    // egui only supports convex filled paths. Reject malformed/non-convex
    // fixtures rather than treating an enclosing region as fully opaque.
    let mut winding=0.0_f32;
    for i in 0..points.len(){
        let a=points[i];
        let b=points[(i+1)%points.len()];
        for p in points{
            let cross=(b.x-a.x)*(p.y-a.y)-(b.y-a.y)*(p.x-a.x);
            if cross.abs()<=0.001{continue;}
            if winding!=0.0&&cross.signum()!=winding{return;}
            winding=cross.signum();
        }
    }
    if winding==0.0{return;}
    convex_fill_strips(Rect::from_points(points),clip,|y|{
        let (mut left,mut right)=(f32::INFINITY,f32::NEG_INFINITY);
        for i in 0..points.len(){
            let a=points[i];
            let b=points[(i+1)%points.len()];
            if y<a.y.min(b.y)||y>a.y.max(b.y){continue;}
            if a.y==b.y{
                left=left.min(a.x.min(b.x));right=right.max(a.x.max(b.x));
            }else{
                let x=a.x+(b.x-a.x)*(y-a.y)/(b.y-a.y);
                left=left.min(x);right=right.max(x);
            }
        }
        (left<=right).then_some((left,right))
    },out);
}
fn caption_paint(output:&egui::FullOutput,label:&str,widget:Rect)->Vec<CaptionPaint>{
    fn visit(shape:&egui::Shape,clip:Rect,widget:Rect,label:&str,out:&mut Vec<CaptionPaint>,
        tess:&mut egui::epaint::Tessellator,opaque_textures:&std::collections::BTreeSet<egui::TextureId>){
        match shape{
            egui::Shape::Text(text) if text.galley.text()==label=>{
                out.push(CaptionPaint::Text{
                    rect:text.galley.rect.translate(text.pos.to_vec2()),clip,elided:text.galley.elided
                });
            }
            // Two conservative interior strips of a rounded fill.
            // Never treat its transparent corner arcs as opaque.
            // Translucent fills, strokes and arbitrary meshes are excluded.
            egui::Shape::Rect(shape) if shape.fill.a()==255&&shape.brush.is_none()&&shape.blur_width==0.0=>{
                let r=shape.rect;
                let c=shape.corner_radius;
                let radius=f32::from(c.nw.max(c.ne).max(c.sw).max(c.se));
                for solid in [r.shrink2(egui::vec2(radius,0.0)),
                    r.shrink2(egui::vec2(0.0,radius))]{
                    let visible=solid.intersect(clip);
                    if visible.is_positive(){out.push(CaptionPaint::OpaqueRect(visible));}
                }
            }
            egui::Shape::Circle(shape) if shape.fill.a()==255=>
                ellipse_fill_strips(shape.center,egui::Vec2::splat(shape.radius),clip.intersect(widget),out),
            egui::Shape::Ellipse(shape) if shape.fill.a()==255=>
                ellipse_fill_strips(shape.center,shape.radius,clip.intersect(widget),out),
            egui::Shape::Path(shape) if shape.closed&&shape.fill.a()==255=>
                convex_path_fill_strips(&shape.points,clip.intersect(widget),out),
            egui::Shape::Text(text) if text.opacity_factor>=1.0=>{
                let bounds=text.visual_bounding_rect().intersect(clip).intersect(widget);
                if bounds.is_positive(){out.push(CaptionPaint::OtherText(bounds));}
            }
            egui::Shape::Vec(shapes)=>for shape in shapes{visit(shape,clip,widget,label,out,tess,opaque_textures);},
            _=>{}
        }
        // Only inspect non-text primitives here; font alpha is not implied by
        // the color of a text vertex. Skip the already-proven ordinary fills
        // unless they also have a stroke, brush or blur.
        let needs_mesh=match shape{
            egui::Shape::Rect(r)=>!r.stroke.is_empty()||r.brush.is_some()||r.blur_width>0.0,
            egui::Shape::Circle(c)=>!c.stroke.is_empty(),
            egui::Shape::Ellipse(e)=>!e.stroke.is_empty(),
            egui::Shape::Path(p)=>!p.stroke.is_empty(),
            egui::Shape::LineSegment{..}|egui::Shape::QuadraticBezier(_)|
            egui::Shape::CubicBezier(_)|egui::Shape::Mesh(_)=>true,
            _=>false,
        };
        let visible_clip=clip.intersect(widget);
        if needs_mesh&&visible_clip.is_positive()&&shape.visual_bounding_rect().intersects(visible_clip){
            tess.set_clip_rect(visible_clip);
            let mut primitives=Vec::new();
            tess.tessellate_clipped_shape(egui::epaint::ClippedShape{clip_rect:visible_clip,shape:shape.clone()},&mut primitives);
            for primitive in primitives{
                if let egui::epaint::Primitive::Mesh(mesh)=primitive.primitive{
                    for indices in mesh.triangles(){
                        let vertices=indices.map(|i|mesh.vertices[i as usize]);
                        if vertices.iter().all(|v|v.color.a()==255)&&
                            (opaque_textures.contains(&mesh.texture_id)||
                            (mesh.texture_id==egui::TextureId::default()&&vertices.iter().all(|v|v.uv==egui::epaint::WHITE_UV))){
                            let points=vertices.map(|v|v.pos);
                            if Rect::from_points(&points).intersects(primitive.clip_rect){
                                out.push(CaptionPaint::OpaqueTriangle(points,primitive.clip_rect));
                            }
                        }
                    }
                }
            }
        }
    }
    // A texture is proven opaque only by a full upload in this output, with
    // no subsequent transparent patch. Unknown cached textures stay unknown.
    let mut opaque_textures=std::collections::BTreeSet::new();
    for (id,delta) in &output.textures_delta.set{
        if *id==egui::TextureId::default(){continue;}
        let egui::ImageData::Color(image)=&delta.image;
        let opaque=image.pixels.iter().all(|p|p.a()==255);
        if !opaque{opaque_textures.remove(id);}
        else if delta.pos.is_none(){opaque_textures.insert(*id);}
    }
    let mut tess=egui::epaint::Tessellator::new(output.pixels_per_point,
        egui::epaint::TessellationOptions::default(),[1,1],Vec::new());
    let mut out=Vec::new();
    for shape in &output.shapes{visit(&shape.shape,shape.clip_rect,widget,label,&mut out,&mut tess,&opaque_textures);}
    out
}
// Clip a triangle to the protected caption region. Bounding-box intersection
// alone would incorrectly report a diagonal line passing beside the caption.
fn triangle_overlap_area(points:[egui::Pos2;3],clip:Rect)->f32{
    if !clip.is_positive(){return 0.0;}
    let mut polygon=points.to_vec();
    for (axis,edge,lower) in [(0,clip.left(),true),(0,clip.right(),false),
        (1,clip.top(),true),(1,clip.bottom(),false)]{
        let coord=|p:egui::Pos2|if axis==0{p.x}else{p.y};
        let inside=|p:egui::Pos2|if lower{coord(p)>=edge}else{coord(p)<=edge};
        let mut next=Vec::new();
        if polygon.is_empty(){return 0.0;}
        let mut prev=*polygon.last().unwrap();
        for &point in &polygon{
            if inside(prev)!=inside(point){
                let t=(edge-coord(prev))/(coord(point)-coord(prev));
                next.push(prev+(point-prev)*t);
            }
            if inside(point){next.push(point);}
            prev=point;
        }
        polygon=next;
    }
    if polygon.len()<3{return 0.0;}
    let origin=polygon[0];
    polygon[1..].windows(2).map(|pair|{
        let a=pair[0]-origin;let b=pair[1]-origin;
        (a.x*b.y-a.y*b.x)*0.5
    }).sum::<f32>().abs()
}
/// Check a named caption within a known visible slot. Horizontal clipping is
/// allowed only for an explicitly overflow-capable value; vertical clipping
/// and significant opaque occlusion remain failures. This is not a global text audit:
/// offscreen scroll rows and editable text have distinct visibility policies.
pub(crate) fn assert_caption_visibility(output:&egui::FullOutput,label:&str,widget:Rect,
    allow_horizontal_overflow:bool)->Rect{
    let paint=caption_paint(output,label,widget);
    let mut failure="missing painted caption";
    for (index,entry) in paint.iter().enumerate(){
        let CaptionPaint::Text{rect,clip,elided}=*entry else{continue};
        if !rect.intersect(widget).is_positive(){continue;}
        let visible=rect.intersect(clip).intersect(widget);
        if !visible.is_positive(){failure="fully clipped caption";continue;}
        if rect.top()<clip.top()-1.0||rect.bottom()>clip.bottom()+1.0
            ||rect.top()<widget.top()-1.0||rect.bottom()>widget.bottom()+1.0{
            failure="vertically clipped caption";continue;
        }
        if !allow_horizontal_overflow && (elided||
            rect.left()<clip.left()-1.0||rect.right()>clip.right()+1.0||
            rect.left()<widget.left()-1.0||rect.right()>widget.right()+1.0){
            failure="horizontally clipped or elided required caption";continue;
        }
        // Subtract the union of later opaque fills. Significant partial
        // coverage is also rejected; ignore a 1pt edge tolerance to avoid
        // interpreting antialiasing or subpixel boundary noise as occlusion.
        let core=visible.shrink(1.0);
        let mut partial=false;
        let mut text_overlap=false;
        let mut remaining=vec![visible];
        for entry in &paint[index+1..]{
            let cover=match *entry{
                CaptionPaint::OpaqueRect(cover)=>cover,
                CaptionPaint::OpaqueTriangle(points,clip)=>{
                    partial|=triangle_overlap_area(points,core.intersect(clip))>1.0;
                    continue;
                }
                CaptionPaint::OtherText(bounds)=>{
                    let overlap=core.intersect(bounds);
                    if overlap.width()>1.0&&overlap.height()>1.0{text_overlap=true;}
                    continue;
                }
                _=>continue,
            };
            let overlap=core.intersect(cover);
            partial|=overlap.width()>1.0&&overlap.height()>1.0;
            remaining=remaining.into_iter().flat_map(|part|{
                let hit=part.intersect(cover);
                if !hit.is_positive(){return vec![part];}
                [
                    Rect::from_min_max(part.min,egui::pos2(part.right(),hit.top())),
                    Rect::from_min_max(egui::pos2(part.left(),hit.bottom()),part.max),
                    Rect::from_min_max(egui::pos2(part.left(),hit.top()),egui::pos2(hit.left(),hit.bottom())),
                    Rect::from_min_max(egui::pos2(hit.right(),hit.top()),egui::pos2(part.right(),hit.bottom())),
                ].into_iter().filter(|rect|rect.is_positive()).collect::<Vec<_>>()
            }).collect();
            if remaining.is_empty(){break;}
        }
        if remaining.is_empty(){
            failure="fully occluded caption";continue;
        }
        if partial{
            failure="partially occluded caption";continue;
        }
        if text_overlap{
            failure="overlapping caption text bounds";continue;
        }
        return rect;
    }
    panic!("{failure}: {label} in {widget:?}");
}
pub(crate) fn assert_painted_caption(output:&egui::FullOutput,label:&str,widget:Rect)->Rect{
    assert_caption_visibility(output,label,widget,false)
}


 
/// Independent trace for production component calls, separate from fixed slots.
#[derive(Clone,Copy,Debug)]
pub(crate) struct ComponentGeometry{
    pub role:&'static str,
    pub rect:Rect,
    pub clip:Rect,
    pub minimum_height:Option<f32>,
    hit:Option<ControlHit>,
    pub registry:Option<RegistryActionGeometry>,
    pub form:Option<FormViewportGeometry>,
}
impl ComponentGeometry{
    pub(crate) fn control_id(&self)->Option<egui::Id>{self.hit.map(|hit|hit.id)}
    pub(crate) fn control_hit_rect(&self)->Option<Rect>{self.hit.map(|hit|hit.rect)}
}
#[derive(Clone,Copy,Debug)]
pub(crate) struct FormViewportGeometry{
    pub outer:Rect,
    pub inner:Rect,
}
#[derive(Clone,Copy,Debug)]
pub(crate) struct RegistryActionGeometry{
    pub label:&'static str,
    pub cell:Rect,
    pub viewport:Rect,
    pub row:usize,
}
#[derive(Clone,Copy,Debug)]
struct ControlHit{
    id:egui::Id,
    layer:egui::LayerId,
    rect:Rect,
    enabled:bool,
    clicked:bool,
}
thread_local!{
    static COMPONENT_TRACE:RefCell<Option<Vec<ComponentGeometry>>>=RefCell::new(None);
}
pub(crate) fn begin_component_geometry(){
    COMPONENT_TRACE.with(|trace|*trace.borrow_mut()=Some(Vec::new()));
}
pub(crate) fn record_component_geometry(role:&'static str,rect:Rect,clip:Rect,minimum_height:Option<f32>){
    COMPONENT_TRACE.with(|trace|{
        if let Some(samples)=trace.borrow_mut().as_mut(){
            samples.push(ComponentGeometry{role,rect,clip,minimum_height,hit:None,registry:None,form:None});
        }
    });
}
/// Record the native response, not an estimate derived from the painted slot.
pub(crate) fn record_control_response(role:&'static str,response:&egui::Response,clip:Rect,minimum_height:Option<f32>){
    COMPONENT_TRACE.with(|trace|{
        if let Some(samples)=trace.borrow_mut().as_mut(){
            samples.push(ComponentGeometry{role,rect:response.rect,clip,minimum_height,registry:None,form:None,
                hit:Some(ControlHit{id:response.id,layer:response.layer_id,
                    rect:response.interact_rect,enabled:response.enabled()&&(response.sense.senses_click()||response.sense.senses_drag()),clicked:response.clicked()})});
        }
    });
}
/// Attach the independent owner cell and pre-cell viewport to the native
/// button sample. Missing or bypassed native rendering is a test failure.
pub(crate) fn record_registry_action(label:&'static str,response:&egui::Response,cell:Rect,viewport:Rect,row:usize){
    COMPONENT_TRACE.with(|trace|{
        if let Some(samples)=trace.borrow_mut().as_mut(){
            let sample=samples.iter_mut().rev().find(|sample|sample.role=="button"
                &&sample.hit.is_some_and(|hit|hit.id==response.id))
                .expect("registry action must reach the native button renderer");
            assert!(sample.registry.is_none(),"duplicate registry action trace");
            sample.registry=Some(RegistryActionGeometry{label,cell,viewport,row});
        }
    });
}
fn registry_rect_inside(inner:Rect,outer:Rect,tolerance:f32)->bool{
    inner.is_positive()&&outer.is_positive()&&outer.expand(tolerance).contains_rect(inner)
}
/// Cell overflow is forbidden even on offscreen rows. Only the independent
/// viewport may legitimately hide part of an action.
fn assert_registry_action_bounds(sample:&ComponentGeometry,tolerance:f32)->bool{
    let owned=sample.registry.expect("registry action metadata");
    let interior=owned.cell.shrink2(egui::vec2(theme::SPACE_6,0.0));
    assert_rect_inside(owned.label,sample.rect,interior,tolerance);
    if !registry_rect_inside(sample.rect,owned.viewport,tolerance){return false;}
    assert_rect_inside(owned.label,sample.rect,sample.clip,tolerance);
    let hit=sample.hit.expect("registry native hit");
    if hit.enabled{
        assert_rect_inside(owned.label,sample.rect,hit.rect,tolerance);
        assert_rect_inside(owned.label,hit.rect,sample.rect,tolerance);
    }
    true
}
/// Independent table cell trace, native input response and actual paint are
/// three different observations. A missing input or outline is a failure.
pub(crate) fn registry_input_targets(samples:&[ComponentGeometry],screen:Rect,output:&egui::FullOutput)
    ->Vec<(Rect,Rect,egui::Id,bool)>{
    // Measure against the independent table row and column-rule painter.
    fn painted_rule(shape:&egui::Shape,clip:Rect,rule:Rect,visible:Rect)->usize{
        match shape{
            // The independent grid reference is geometric. Disabled painters
            // may tint a solid rule; do not mistake its ink for absent geometry.
            egui::Shape::Rect(r) if r.fill.a()>0&&r.stroke.width==0.0
                &&edges_near(r.rect,rule)&&clip.expand(0.5).contains_rect(visible)=>1,
            egui::Shape::Vec(shapes)=>shapes.iter().map(|s|painted_rule(s,clip,rule,visible)).sum(),
            _=>0,
        }
    }
    let final_viewport=samples.iter().find(|s|s.role=="reserved registry viewport")
        .expect("actual account viewport");
    let final_viewport=final_viewport.rect.intersect(final_viewport.clip).intersect(screen);
    // The ten-row reservation includes blank card space when fewer rows exist.
    // Select the painted perimeter by the actual visible data, not that blank
    // reservation. Still require a unique frame containing every visible row.
    let data_bounds=samples.iter().filter(|s|s.role=="registry grid row")
        .map(|s|s.rect.intersect(s.clip).intersect(final_viewport))
        .filter(|rect|rect.is_positive()).fold(Rect::NOTHING,|bounds,rect|bounds.union(rect));
    assert!(data_bounds.is_positive(),"actual account table must expose data");
    let frames=samples.iter().filter(|s|s.role=="table"
        &&s.rect.top()<=final_viewport.top()+0.5
        &&s.rect.expand(0.5).contains_rect(data_bounds)).collect::<Vec<_>>();
    assert_eq!(frames.len(),1,"unique actual account table perimeter: viewport={final_viewport:?}, data={data_bounds:?}");
    let frame=frames[0];
    // The approved 1pt inside perimeter owns the outer edge; a deferred
    // column rule stops there rather than painting over the frame.
    let rule_interior=frame.rect.shrink(1.0);
    let cells=samples.iter().filter(|s|s.role=="registry input cell");
    let mut targets=Vec::new();
    let mut checked_rows=Vec::new();
    for cell in cells{
        let rows=samples.iter().filter(|s|s.role=="registry grid row"&&s.rect.contains(cell.rect.center())).collect::<Vec<_>>();
        assert_eq!(rows.len(),1,"registry input must belong to one grid row");
        let row=rows[0];
        let viewport=row.clip.intersect(final_viewport);
        if !row.rect.intersect(viewport).is_positive(){continue;}
        let rules=samples.iter().filter(|s|s.role=="table column divider"
            &&(s.rect.top()-row.rect.top()).abs()<=0.5
            &&(s.rect.bottom()-(row.rect.bottom()-theme::SOFT_DIVIDER_WIDTH)).abs()<=0.5
            &&row.rect.contains(s.rect.center())).collect::<Vec<_>>();
        assert_eq!(rules.len(),3,"four account columns must have three actual grid boundaries");
        // Each row has three editors but a single set of structural rules.
        // Inspect their actual paint once per frame/row, not once per editor.
        let check_paint=!checked_rows.contains(&row.rect);
        if check_paint{checked_rows.push(row.rect);}
        let mut left=row.rect.left();
        let mut right=row.rect.right();
        for rule in rules{
            let x=rule.rect.center().x;
            if x<cell.rect.center().x{left=left.max(x);}else{right=right.min(x);}
            let expected_rule=rule.rect.intersect(rule_interior);
            let visible=expected_rule.intersect(viewport);
            if check_paint&&visible.is_positive()&&x>viewport.left()&&x<viewport.right(){
                let count:usize=output.shapes.iter().map(|s|painted_rule(&s.shape,s.clip_rect,expected_rule,visible)).sum();
                assert_eq!(count,1,"missing or duplicate actual account column rule: {:?}, visible={:?}, viewport={:?}, enabled={:?}",rule.rect,visible,viewport,
                    samples.iter().filter(|s|s.role=="input"&&s.hit.is_some()&&cell.rect.contains(s.rect.center())).map(|s|s.hit.unwrap().enabled).collect::<Vec<_>>());
            }
        }
        let grid=Rect::from_min_max(egui::pos2(left,row.rect.top()),egui::pos2(right,row.rect.bottom()));
        assert_geometry_value("registry grid","height",row.rect.height(),42.0,0.5);
        let visible=grid.intersect(viewport);
        if !visible.is_positive(){continue;}
        let matches=samples.iter().filter(|s|s.role=="input"&&s.hit.is_some()
            &&cell.rect.contains(s.rect.center())).collect::<Vec<_>>();
        assert_eq!(matches.len(),1,"registry cell must render exactly one native editor: {:?}",cell.rect);
        let native=matches[0];
        let hit=native.hit.expect("registry input native hit");
        assert_rect_geometry("registry native editor",native.rect,grid,0.5);
        assert_rect_geometry("registry native visible bounds",native.rect.intersect(native.clip).intersect(screen),visible,0.5);
        if hit.enabled{
            assert_rect_geometry("registry native hit bounds",hit.rect.intersect(screen),visible,0.5);
        }
        assert!(!targets.iter().any(|&(_,_,id,_)|id==hit.id),"duplicate registry editor ID");
        targets.push((grid,viewport.intersect(grid),hit.id,hit.enabled));
    }
    targets
}
/// Actual visible outer perimeter, including both neutral and accent strokes.
pub(crate) fn assert_single_input_perimeter(output:&egui::FullOutput,
    target:Rect,viewport:Rect,screen:Rect,expected:Option<egui::Stroke>)->egui::CornerRadius{
    fn collect(shape:&egui::Shape,clip:Rect,target:Rect,
        out:&mut Vec<(Rect,Rect,egui::Stroke,egui::StrokeKind,egui::CornerRadius)>){
        match shape{
            egui::Shape::Rect(s) if s.stroke.width>0.0&&s.stroke.color.a()>0&&
                (s.rect.left()-target.left()).abs()<=3.0&&
                (s.rect.right()-target.right()).abs()<=3.0&&
                (s.rect.top()-target.top()).abs()<=3.0&&
                (s.rect.bottom()-target.bottom()).abs()<=3.0=>{
                    out.push((s.rect,clip,s.stroke,s.stroke_kind,s.corner_radius));
                }
            egui::Shape::Vec(shapes)=>for shape in shapes{collect(shape,clip,target,out);},
            _=>{}
        }
    }
    let mut found=Vec::new();
    for paint in &output.shapes{collect(&paint.shape,paint.clip_rect,target,&mut found);}
    assert!(target.intersect(viewport).intersect(screen).is_positive(),"perimeter fixture must be visible");
    assert_eq!(found.len(),1,"missing or duplicate input perimeter: {target:?}");
    let (actual,clip,stroke,kind,corners)=found[0];
    assert_rect_geometry("input perimeter",actual,target,0.5);
    assert_rect_geometry("input perimeter visible bounds",
        actual.intersect(clip).intersect(screen),target.intersect(viewport).intersect(screen),0.5);
    assert_eq!(kind,egui::StrokeKind::Inside);
    if let Some(expected)=expected{
        assert_geometry_value("input perimeter","stroke width",stroke.width,expected.width,0.01);
        assert_eq!(stroke.color,expected.color,"input perimeter role ink");
    }
    corners
}

/// Inspect the final egui shape list, not a call trace or the helper's
/// computed rectangle. Every visible active cell needs exactly one outline;
/// an inactive/disabled cell must not acquire one.
pub(crate) fn assert_registry_input_highlights(output:&egui::FullOutput,
    targets:&[(Rect,Rect,egui::Id,bool)],active:&[egui::Id]){
    fn collect(shape:&egui::Shape,clip:Rect,out:&mut Vec<(egui::Rect,Rect,egui::Stroke,egui::StrokeKind,egui::CornerRadius,egui::Color32)>){
        match shape{
            egui::Shape::Rect(frame) if frame.stroke.width>0.0&&frame.stroke.color.a()>0=>{
                out.push((frame.rect,clip,frame.stroke,frame.stroke_kind,frame.corner_radius,frame.fill));
            }
            egui::Shape::Vec(shapes)=>for shape in shapes{collect(shape,clip,out);},
            _=>{}
        }
    }
    let mut outlines=Vec::new();
    for paint in &output.shapes{collect(&paint.shape,paint.clip_rect,&mut outlines);}
    for &(cell,clip,id,enabled) in targets{
        let expected=cell;
        let visible=expected.intersect(clip);
        if !visible.is_positive(){continue;}
        let found=outlines.iter().filter(|(rect,paint_clip,_,_,_,_)|
            cell.contains(rect.center())&&
            (cell.expand(0.5).contains_rect(*rect)||
                ((rect.center()-expected.center()).length()<=3.0&&
                (rect.width()-expected.width()).abs()<=12.0&&(rect.height()-expected.height()).abs()<=12.0))&&
            rect.intersect(*paint_clip).intersect(visible).is_positive()
        ).collect::<Vec<_>>();
        let wanted=if enabled&&active.contains(&id){1}else{0};
        assert_eq!(found.len(),wanted,"registry highlight missing, unexpected or duplicated: {cell:?}");
        if wanted==1{
            let &(actual,paint_clip,stroke,kind,corners,fill)=found[0];
            assert_rect_geometry("registry highlight",actual,expected,0.5);
            assert_geometry_value("registry highlight","inside stroke width",stroke.width,2.0,0.01);
            assert_eq!(stroke.color,theme::border_ink(theme::BorderRole::Focus));
            assert_eq!(fill,egui::Color32::TRANSPARENT);
            assert_eq!(corners,egui::CornerRadius::same(0));
            assert_eq!(kind,egui::StrokeKind::Inside);
            // The viewport may cut a partially visible row, but the painter
            // must never clip more than that independent cell/viewport.
            assert_rect_geometry("registry highlight visible bounds",
                actual.intersect(paint_clip),visible,0.5);
            // Do not mask an over-wide painter clip by intersecting the
            // expected viewport a second time in the assertion.
            assert_rect_inside("registry highlight paint clip",paint_clip,clip,0.5);
        }
    }
    for &id in active{
        assert!(targets.iter().any(|&(_,_,target,enabled)|target==id&&enabled),
            "required active registry cell was not rendered");
    }
}
fn registry_frame_visible(shape:&egui::Shape,clip:Rect,rect:Rect,tolerance:f32)->bool{
    match shape{
        egui::Shape::Rect(frame)=>frame.stroke.width>0.0&&frame.fill!=egui::Color32::TRANSPARENT
            &&registry_rect_inside(frame.rect,rect,1.0)&&registry_rect_inside(rect,frame.rect,1.0)
            &&registry_rect_inside(frame.rect,clip,tolerance),
        egui::Shape::Vec(shapes)=>shapes.iter().any(|shape|registry_frame_visible(shape,clip,rect,tolerance)),
        _=>false,
    }
}
/// Check full native frame and caption, not an already clipped intersection.
pub(crate) fn assert_registry_actions(output:&egui::FullOutput,samples:&[ComponentGeometry])->Vec<usize>{
    let tolerance=0.5/output.pixels_per_point.max(1.0);
    let actions=samples.iter().filter(|s|s.registry.is_some()).collect::<Vec<_>>();
    let mut visible=Vec::new();
    for (i,sample) in actions.iter().enumerate(){
        let owned=sample.registry.unwrap();
        if i==0||actions[i-1].registry.unwrap().cell!=owned.cell{
            let group=actions[i..].iter().take_while(|next|next.registry.unwrap().cell==owned.cell);
            let bounds=group.fold(Rect::NOTHING,|rect,next|rect.union(next.rect));
            assert_geometry_value(owned.label,"action group horizontal center",bounds.center().x,
                owned.cell.center().x,tolerance);
        }else{
            assert_geometry_value(owned.label,"action gap",actions[i-1].rect.left()-sample.rect.right(),
                theme::SPACE_8,tolerance);
        }
        assert_geometry_value(owned.label,"action vertical center",sample.rect.center().y,
            owned.cell.center().y,tolerance);
        if !assert_registry_action_bounds(sample,tolerance){continue;}
        assert!(output.shapes.iter().any(|paint|registry_frame_visible(&paint.shape,paint.clip_rect,sample.rect,tolerance)),
            "{}: missing or clipped native button frame {:?}",owned.label,sample.rect);
        assert_painted_caption(output,owned.label,sample.rect);
        visible.push(owned.row);
    }
    visible
}
/// Mark native response samples inside this form, excluding header/footer
/// and controls on a different popup layer. Nested list controls remain
/// subject to the outer horizontal bound.
pub(crate) fn form_trace_start()->Option<usize>{
    COMPONENT_TRACE.with(|trace|trace.borrow().as_ref().map(Vec::len))
}
/// Insert the actual returned fixed row before its descendants, preserving
/// the original trace order without a dependency from low-level geometry.
pub(crate) fn record_fixed_layout_row(start:Option<usize>,rect:Rect,clip:Rect){
    if let Some(start)=start{
        COMPONENT_TRACE.with(|trace|{
            if let Some(samples)=trace.borrow_mut().as_mut(){
                samples.insert(start,ComponentGeometry{role:"fixed layout row",rect,clip,
                    minimum_height:None,hit:None,registry:None,form:None});
            }
        });
    }
}
pub(crate) fn record_form_viewport(start:Option<usize>,outer:Rect,inner:Rect,layer:egui::LayerId){
    if let Some(start)=start{
        COMPONENT_TRACE.with(|trace|{
            if let Some(samples)=trace.borrow_mut().as_mut(){
                for sample in &mut samples[start..]{
                    if sample.hit.is_some_and(|hit|hit.layer==layer){
                        sample.form=Some(FormViewportGeometry{outer,inner});
                    }
                }
                samples.push(ComponentGeometry{role:"stable form viewport",rect:inner,clip:outer,
                    minimum_height:None,hit:None,registry:None,form:Some(FormViewportGeometry{outer,inner})});
            }
        });
    }
}
fn assert_form_control_bounds(sample:&ComponentGeometry,tolerance:f32)->bool{
    let form=sample.form.expect("form owner");
    // Check the independently measured outer slot and actual native inner
    // rectangle, not an already clipped intersection or reported budget.
    // Independent approved 30pt total reservation and 12pt native-inner
    // clearance; do not derive the expectation from the production spacing token.
    let right=(form.outer.right()-30.0).min(form.inner.right()-12.0);
    assert!(sample.rect.is_positive()&&sample.rect.left()>=form.inner.left()-tolerance
        &&sample.rect.right()<=right+tolerance,
        "{}: form control {:?} crosses reserved rail boundary {right}",sample.role,sample.rect);
    // Vertical scrolling (including a nested list) can hide controls.
    // Horizontal containment is still required for every such control.
    let top=form.inner.top().max(sample.clip.top());
    let bottom=form.inner.bottom().min(sample.clip.bottom());
    if sample.rect.top()<top-tolerance||sample.rect.bottom()>bottom+tolerance{return false;}
    assert_rect_inside(sample.role,sample.rect,sample.clip,tolerance);
    let hit=sample.hit.expect("native control response");
    if hit.enabled{
        assert_rect_inside(sample.role,sample.rect,hit.rect,tolerance);
        assert_rect_inside(sample.role,hit.rect,sample.rect,tolerance);
    }
    true
}
pub(crate) fn assert_form_controls(samples:&[ComponentGeometry],tolerance:f32)->usize{
    let mut visible=0;
    for sample in samples.iter().filter(|s|s.form.is_some()){
        let form=sample.form.unwrap();
        assert_rect_inside("native form viewport",form.inner,form.outer,tolerance);
        if sample.hit.is_some()&&assert_form_control_bounds(sample,tolerance){visible+=1;}
    }
    visible
}
/// Only independently interactive controls on the SAME layer may conflict.
/// Container geometry is not a hit target; cross-layer popup overlap is
/// intentional and checked separately by modal input-routing regressions.
pub(crate) fn assert_independent_control_hits(samples:&[ComponentGeometry],screen:Rect,case:&str){
    let controls=samples.iter().filter_map(|sample|{
        let hit=sample.hit?;
        let visible=hit.rect.intersect(screen);
        if !hit.enabled||!visible.is_positive(){return None;}
        Some((sample,hit,visible))
    }).collect::<Vec<_>>();
    for (index,(a,ah,ar)) in controls.iter().enumerate(){
        for (b,bh,br) in &controls[index+1..]{
            if ah.layer!=bh.layer{continue;}
            if ah.id==bh.id{
                assert!(edges_near(*ar,*br),
                    "{case}: reused control ID {:?} at different positions: {} {:?}, {} {:?}",ah.id,a.role,ar,b.role,br);
                continue;
            }
            // Only explicit registry row/child containment is intentional.
            let row_contains=|role:&str,parent:Rect,child:Rect|
                role=="registry row"&&parent.expand(0.5).contains_rect(child)
                    &&!edges_near(parent,child);
            let nested=(a.role!="registry row"&&row_contains(b.role,*br,*ar))
                ||(b.role!="registry row"&&row_contains(a.role,*ar,*br));
            let overlap=ar.intersect(*br);
            assert!(nested||overlap.width()<=1.0||overlap.height()<=1.0,
                "{case}: independent hit collision {} {:?} with {} {:?}; overlap={overlap:?}",a.role,ar,b.role,br);
            assert!(!(ah.clicked&&bh.clicked),
                "{case}: two independent controls activated on the same frame: {} {:?}, {} {:?}",a.role,ar,b.role,br);
        }
    }
}
pub(crate) fn finish_component_geometry(screen:Rect)->Vec<ComponentGeometry>{
    let samples=COMPONENT_TRACE.with(|trace|trace.borrow_mut().take().expect("component trace not started"));
    for sample in &samples{
        let ComponentGeometry{role,rect,clip,minimum_height,..}=*sample;
        assert!([rect.left(),rect.right(),rect.top(),rect.bottom()].iter().all(|v|v.is_finite()),
            "{role}: non-finite actual component geometry {rect:?}");
        // Overscan and nested scroll contents are allowed outside the viewport.
        let visible=rect.intersect(clip).intersect(screen);
        if !visible.is_positive(){continue;}
        assert!(rect.is_positive(),"{role}: invalid visible allocation {rect:?}");
        assert_rect_inside(role,visible,screen,0.5);
        if let Some(height)=minimum_height{
            assert!(rect.height()+1.0>=height,
                "{role}: actual control height {} below shared minimum {height}",rect.height());
        }
    }
    samples
}
pub(crate) fn assert_component_roles(samples:&[ComponentGeometry],required:&[&str]){
    for role in required{
        assert!(samples.iter().any(|sample|sample.role==*role&&sample.rect.is_positive()),
            "actual workflow never reached shared {role} renderer");
    }
}

#[cfg(test)]
mod shared_component_screen_trace_tests{
    use super::*;
    fn hit_sample(role:&'static str,id:&str,rect:Rect,layer:egui::Order,enabled:bool,clicked:bool)->ComponentGeometry{
        ComponentGeometry{role,rect,clip:rect,minimum_height:None,registry:None,form:None,
            hit:Some(ControlHit{id:egui::Id::new(id),layer:egui::LayerId::new(layer,egui::Id::new("hit-layer")),
                rect,enabled,clicked})}
    }
    #[test]
    fn stable_form_detector_rejects_rail_overlap_and_horizontal_clip(){
        let outer=Rect::from_min_size(egui::pos2(20.0,20.0),egui::vec2(300.0,200.0));
        let inner=outer.with_max_x(outer.right()-18.0);
        let rect=Rect::from_min_max(egui::pos2(30.0,30.0),egui::pos2(outer.right()-30.0,66.0));
        let mut good=hit_sample("input","form",rect,egui::Order::Middle,true,false);
        good.clip=inner;good.form=Some(FormViewportGeometry{outer,inner});
        assert!(assert_form_control_bounds(&good,0.25));
        let mut overflow=good;overflow.rect=rect.with_max_x(rect.right()+1.0);
        assert!(std::panic::catch_unwind(||assert_form_control_bounds(&overflow,0.25)).is_err());
        let mut clipped=good;clipped.clip=inner.with_max_x(rect.right()-1.0);
        assert!(std::panic::catch_unwind(||assert_form_control_bounds(&clipped,0.25)).is_err());
        let mut hit=good;hit.hit.as_mut().unwrap().rect=rect.with_max_x(rect.right()-1.0);
        assert!(std::panic::catch_unwind(||assert_form_control_bounds(&hit,0.25)).is_err());
        let mut offscreen=good;offscreen.rect=rect.translate(egui::vec2(0.0,-150.0));
        assert!(!assert_form_control_bounds(&offscreen,0.25));
        offscreen.rect=offscreen.rect.with_max_x(rect.right()+1.0);
        assert!(std::panic::catch_unwind(||assert_form_control_bounds(&offscreen,0.25)).is_err());
    }

    #[test]
    fn hit_detector_distinguishes_intentional_layer_overlap_disabled_and_adjacent_controls(){
        let screen=Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(400.0,300.0));
        let a=Rect::from_min_size(egui::pos2(20.0,20.0),egui::vec2(100.0,40.0));
        let b=a.translate(egui::vec2(100.0,0.0));
        let samples=[
            hit_sample("button","a",a,egui::Order::Middle,true,true),
            hit_sample("input","b",b,egui::Order::Middle,true,false),
            hit_sample("dropdown option","c",a,egui::Order::Foreground,true,false),
            hit_sample("checkbox","d",a,egui::Order::Middle,false,false),
        ];
        assert_independent_control_hits(&samples,screen,"intentional overlaps");
    }
    #[test]
    fn registry_row_allows_contained_child_but_not_duplicate_activation_or_partial_overlap(){
        let screen=Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(400.0,300.0));
        let row=Rect::from_min_size(egui::pos2(20.0,20.0),egui::vec2(200.0,40.0));
        let child=Rect::from_min_size(egui::pos2(170.0,25.0),egui::vec2(30.0,30.0));
        let parent=hit_sample("registry row","row",row,egui::Order::Middle,true,false);
        let leaf=hit_sample("remove action","remove",child,egui::Order::Middle,true,true);
        assert_independent_control_hits(&[parent,leaf],screen,"nested child");
        let active_parent=hit_sample("registry row","row",row,egui::Order::Middle,true,true);
        let protruding=hit_sample("remove action","remove",child.translate(egui::vec2(30.0,0.0)),egui::Order::Middle,true,false);
        for pair in [[active_parent,leaf],[parent,protruding]]{
            assert!(std::panic::catch_unwind(||assert_independent_control_hits(&pair,screen,"invalid nested child")).is_err());
        }
    }
    #[test]
    fn hit_detector_rejects_overlap_duplicate_id_and_duplicate_activation(){
        let screen=Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(400.0,300.0));
        let a=Rect::from_min_size(egui::pos2(20.0,20.0),egui::vec2(100.0,40.0));
        let first=hit_sample("button","a",a,egui::Order::Middle,true,true);
        for second in [
            hit_sample("input","b",a.translate(egui::vec2(50.0,0.0)),egui::Order::Middle,true,false),
            hit_sample("input","a",a.translate(egui::vec2(120.0,0.0)),egui::Order::Middle,true,false),
            hit_sample("checkbox","b",a.translate(egui::vec2(120.0,0.0)),egui::Order::Middle,true,true),
        ]{
            assert!(std::panic::catch_unwind(||
                assert_independent_control_hits(&[first,second],screen,"malformed hits")).is_err());
        }
    }
    fn paint_case(mode:&str)->(egui::FullOutput,Rect){
        let ctx=test_context();
        let screen=Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(500.0,300.0));
        let widget=Rect::from_min_size(egui::pos2(30.0,30.0),egui::vec2(220.0,40.0));
        let output=ctx.run(egui::RawInput{screen_rect:Some(screen),..Default::default()},|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                let painter=ui.painter();
                let galley=painter.layout_no_wrap("검증 라벨".to_owned(),
                    egui::FontId::proportional(18.0),egui::Color32::WHITE);
                let pos=widget.center()-galley.size()/2.0;
                let ink=galley.rect.translate(pos.to_vec2());
                let clip=match mode{
                    "vertical"=>Rect::from_min_max(egui::pos2(widget.left(),ink.center().y),widget.max),
                    "horizontal"=>Rect::from_min_max(widget.min,egui::pos2(ink.center().x,widget.bottom())),
                    "hidden"=>Rect::from_min_max(widget.min,egui::pos2(ink.left()-2.0,widget.bottom())),
                    _=>widget,
                };
                if mode=="background"{painter.rect_filled(widget,0.0,egui::Color32::BLACK);}
                painter.with_clip_rect(clip).galley(pos,galley,egui::Color32::WHITE);
                if mode=="covered"{painter.rect_filled(widget,0.0,egui::Color32::BLACK);}
                if mode=="rounded"{painter.rect_filled(widget,8.0,egui::Color32::BLACK);}
                if mode=="stroke-cover"||mode=="stroke-outside"{
                    let y=if mode=="stroke-cover"{ink.center().y}else{widget.bottom()+5.0};
                    painter.line_segment([egui::pos2(ink.left(),y),egui::pos2(ink.right(),y)],
                        egui::Stroke::new(6.0_f32,egui::Color32::BLACK));
                }
                if mode=="border-cover"{
                    painter.rect_stroke(Rect::from_min_max(ink.min,egui::pos2(ink.center().x,ink.bottom())),
                        0.0,egui::Stroke::new(6.0_f32,egui::Color32::BLACK),egui::StrokeKind::Middle);
                }
                if mode=="curve-cover"{
                    let p=ink.center();
                    painter.add(egui::epaint::QuadraticBezierShape::from_points_stroke(
                        [p+egui::vec2(-18.0,0.0),p+egui::vec2(0.0,-5.0),p+egui::vec2(18.0,0.0)],
                        false,egui::Color32::TRANSPARENT,egui::Stroke::new(6.0_f32,egui::Color32::BLACK)));
                }
                if mode=="other-text"{
                    painter.text(ink.center(),egui::Align2::CENTER_CENTER,"OVERLAP",
                        egui::FontId::proportional(18.0),egui::Color32::WHITE);
                }
                if mode=="texture-opaque"||mode=="texture-transparent"{
                    let color=if mode=="texture-opaque"{egui::Color32::BLACK}else{egui::Color32::TRANSPARENT};
                    let tex=ctx.load_texture("caption-overlap-fixture",egui::ColorImage::filled([2,2],color),egui::TextureOptions::NEAREST);
                    painter.image(tex.id(),widget,Rect::from_min_max(egui::Pos2::ZERO,egui::pos2(1.0,1.0)),egui::Color32::WHITE);
                }

                if mode=="circle-partial"||mode=="circle-translucent"||mode=="circle-clipped"{
                    let center=ink.center();
                    let color=if mode=="circle-translucent"{egui::Color32::from_black_alpha(80)}
                        else{egui::Color32::BLACK};
                    if mode=="circle-clipped"{
                        let outside=Rect::from_min_max(widget.min,egui::pos2(ink.left()-2.0,widget.bottom()));
                        painter.with_clip_rect(outside).circle_filled(center,10.0,color);
                    }else{painter.circle_filled(center,10.0,color);}
                }
                if mode=="circle-bounds-only"{
                    painter.circle_filled(ink.min-egui::vec2(12.0,12.0),15.0,egui::Color32::BLACK);
                }
                if mode=="ellipse-partial"{
                    painter.add(egui::epaint::EllipseShape::filled(ink.center(),egui::vec2(12.0,8.0),egui::Color32::BLACK));
                }
                if mode=="polygon-partial"||mode=="polygon-outline"{
                    let p=ink.center();
                    let points=vec![p+egui::vec2(-12.0,-10.0),p+egui::vec2(12.0,-10.0),
                        p+egui::vec2(0.0,10.0)];
                    let color=if mode=="polygon-outline"{egui::Color32::TRANSPARENT}else{egui::Color32::BLACK};
                    painter.add(egui::Shape::convex_polygon(points,color,egui::Stroke::NONE));
                }
                if mode=="clipped-cover"{
                    let outside=Rect::from_min_max(widget.min,egui::pos2(ink.left()-2.0,widget.bottom()));
                    painter.with_clip_rect(outside).rect_filled(widget,0.0,egui::Color32::BLACK);
                }
                if mode=="edge-cover"{
                    let edge=Rect::from_min_max(ink.min,egui::pos2(ink.left()+0.5,ink.bottom()));
                    painter.rect_filled(edge,0.0,egui::Color32::BLACK);
                }
                if mode=="covered-split"||mode=="partial-cover"{
                    let middle=widget.center().x;
                    let left=Rect::from_min_max(widget.min,egui::pos2(middle,widget.bottom()));
                    let right=Rect::from_min_max(egui::pos2(middle,widget.top()),widget.max);
                    painter.rect_filled(left,0.0,egui::Color32::BLACK);
                    if mode=="covered-split"{painter.rect_filled(right,0.0,egui::Color32::BLACK);}
                }
                if mode=="translucent"{painter.rect_filled(widget,0.0,egui::Color32::from_black_alpha(80));}
            });
        });
        (output,widget)
    }
    #[test]
    fn caption_detector_accepts_visible_background_and_explicit_horizontal_overflow(){
        for mode in ["normal","background","translucent","horizontal","clipped-cover","edge-cover",
            "circle-bounds-only","circle-translucent","circle-clipped","polygon-outline",
            "stroke-outside","texture-transparent"]{
            let (output,widget)=paint_case(mode);
            assert_caption_visibility(&output,"검증 라벨",widget,mode=="horizontal");
        }
    }
    #[test]
    fn caption_detector_rejects_clipped_missing_and_opaque_covered_text(){
        for (mode,allow,expected) in [
            ("vertical",true,"vertically clipped"),
            ("horizontal",false,"horizontally clipped"),
            ("hidden",true,"fully clipped"),
            ("covered",true,"fully occluded"),
            ("covered-split",true,"fully occluded"),
            ("partial-cover",true,"partially occluded"),
            ("rounded",true,"fully occluded"),
            ("circle-partial",true,"partially occluded"),
            ("ellipse-partial",true,"partially occluded"),
            ("polygon-partial",true,"partially occluded"),
            ("stroke-cover",true,"partially occluded"),
            ("border-cover",true,"partially occluded"),
            ("curve-cover",true,"partially occluded"),
            ("texture-opaque",true,"partially occluded"),
            ("other-text",true,"overlapping caption text bounds"),
        ]{
            let (output,widget)=paint_case(mode);
            let result=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||
                assert_caption_visibility(&output,"검증 라벨",widget,allow)));
            let error=result.expect_err("caption detector accepted malformed paint");
            let message=error.downcast_ref::<String>().map(String::as_str)
                .or_else(||error.downcast_ref::<&str>().copied()).unwrap_or("");
            // egui may omit a completely clipped paint command.
            assert!(message.contains(expected)||(mode=="hidden"&&message.contains("missing painted caption")),
                "{mode}: unexpected failure {message}");
        }
        let (output,widget)=paint_case("normal");
        assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(||
            assert_painted_caption(&output,"존재하지 않는 라벨",widget))).is_err());
    }
    #[test]
    fn registry_action_detector_rejects_clipped_surface_and_hit(){
        let rect=Rect::from_min_size(egui::pos2(30.0,30.0),egui::vec2(60.0,34.0));
        let cell=rect.expand2(egui::vec2(6.0,4.0));
        let viewport=cell.expand(20.0);
        let mut good=hit_sample("button","registry",rect,egui::Order::Middle,true,false);
        good.clip=cell;
        good.registry=Some(RegistryActionGeometry{label:"수정",cell,viewport,row:0});
        assert!(assert_registry_action_bounds(&good,0.25));
        for clip in [rect.with_min_x(rect.left()+2.0),rect.with_max_x(rect.right()-2.0),
            rect.with_min_y(rect.top()+2.0),rect.with_max_y(rect.bottom()-2.0),Rect::NOTHING]{
            let mut bad=good;bad.clip=clip;
            assert!(std::panic::catch_unwind(||assert_registry_action_bounds(&bad,0.25)).is_err());
        }
        let mut bad=good;bad.hit.as_mut().unwrap().rect=rect.shrink(2.0);
        assert!(std::panic::catch_unwind(||assert_registry_action_bounds(&bad,0.25)).is_err());
        let mut bad=good;bad.rect=rect.translate(egui::vec2(-7.0,0.0));
        assert!(std::panic::catch_unwind(||assert_registry_action_bounds(&bad,0.25)).is_err());
        let mut scrolled=good;scrolled.registry.as_mut().unwrap().viewport=rect.with_min_x(rect.center().x);
        scrolled.clip=scrolled.registry.unwrap().viewport;
        assert!(!assert_registry_action_bounds(&scrolled,0.25));
        // The actual paint clip is independent of allocation/hit metadata.
        let ctx=test_context();
        let output=ctx.run(egui::RawInput{screen_rect:Some(viewport),..Default::default()},|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                ui.painter().rect(rect,4.0,egui::Color32::WHITE,
                    egui::Stroke::new(1.0,egui::Color32::BLACK),egui::StrokeKind::Inside);
            });
        });
        assert!(output.shapes.iter().any(|s|registry_frame_visible(&s.shape,viewport,rect,0.25)));
        assert!(!output.shapes.iter().any(|s|registry_frame_visible(&s.shape,
            rect.with_min_x(rect.left()+2.0),rect,0.25)));
        assert!(!output.shapes.iter().any(|s|registry_frame_visible(&s.shape,Rect::NOTHING,rect,0.25)));
    }
    #[test]
    #[should_panic(expected="below shared minimum")]
    fn detector_rejects_visible_control_height_regression(){
        let screen=Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(400.0,300.0));
        begin_component_geometry();
        record_component_geometry("button",Rect::from_min_size(screen.min,egui::vec2(100.0,20.0)),screen,Some(34.0));
        finish_component_geometry(screen);
    }
    #[test]
    fn virtualized_offscreen_allocation_is_not_a_visible_geometry_failure(){
        let screen=Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(400.0,300.0));
        begin_component_geometry();
        record_component_geometry("input",Rect::from_min_size(egui::pos2(0.0,500.0),egui::vec2(100.0,20.0)),screen,Some(36.0));
        assert_eq!(finish_component_geometry(screen).len(),1);
    }
}


/// Real screen popup transition harness. Hold the same records, viewport and
/// scroll state; change only transient UI state in the caller. Capture the final
/// egui pass of *every* displayed frame, not just the settled transition.
pub(crate) fn assert_popup_transition_geometry(
    ctx:&egui::Context,screen:Rect,phases:usize,
    mut render:impl FnMut(&egui::Context,usize)
){
    enable_unaligned_diagnostics(ctx);
    let mut baseline:Option<Vec<Sample>>=None;
    for phase in 0..phases{
        for frame in 0..6{
            let output=ctx.run(egui::RawInput{screen_rect:Some(screen),..Default::default()},|ctx|{
                begin_component_geometry();
                crate::floating_notice::begin_page(ctx,"actual popup transition");
                render(ctx,phase);
                crate::floating_notice::show(ctx);
            });
            let samples=finish_component_geometry(screen);
            assert_no_unaligned(&output,&format!("{} popup phase {phase} frame {frame}",std::thread::current().name().unwrap_or("popup")));
            let slots=samples.into_iter().filter(|s|matches!(s.role,
                "popup"|"input"|"button"|"dropdown"|"checkbox"|"scrollbar"))
                .map(|s|(s.role,s.rect)).collect::<Vec<_>>();
            if phase==0{
                if frame==5{
                    assert!(slots.iter().any(|(role,_)|*role=="popup"),"real popup trace is empty");
                    assert!(slots.iter().any(|(role,_)|*role=="button"),"real popup controls are missing");
                    baseline=Some(slots);
                }
            }else{
                assert_layout_rects_invariant(baseline.as_ref().unwrap(),&slots);
            }
        }
    }
}

/// Isolated test gateway for rendering screen-owned popups without touching
/// any real catalog or operational database. Mutations are never authorized
/// beyond the UI permission bit and always fail if accidentally dispatched.
pub(crate) struct PopupGeometryGateway{
    pub writable:bool,
}
impl crate::gateway::BandoGateway for PopupGeometryGateway{
    fn load_catalog(&self)->Result<serde_json::Value,String>{
        Err("isolated popup fixture".into())
    }
    fn load_working_source(&self)->Result<crate::preview_store::WorkingSource,String>{
        Err("isolated popup fixture".into())
    }
    fn save_working_source(&self,_:&crate::preview_store::WorkingSource)->Result<u64,String>{
        Err("popup fixture may not write".into())
    }
    fn execute(&self,_:crate::gateway::ReadOperation,_:serde_json::Value)->Result<serde_json::Value,String>{
        Err("isolated popup fixture".into())
    }
    fn model_group_write_enabled(&self)->bool{self.writable}
    fn product_write_enabled(&self)->bool{self.writable}
    fn shipping_write_enabled(&self)->bool{self.writable}
    fn excel_write_enabled(&self)->bool{self.writable}
}

// A separate trace for nonstandard hit rectangles. Existing component traces
// retain their original contract and no production code allocates a trace.
thread_local!{
    static HIGHLIGHT_TARGETS:RefCell<Option<Vec<(&'static str,Rect,Rect)>>>=RefCell::new(None);
}
pub(crate) fn record_highlight_target(role:&'static str,rect:Rect,clip:Rect){
    HIGHLIGHT_TARGETS.with(|trace|{
        if let Some(samples)=trace.borrow_mut().as_mut(){samples.push((role,rect,clip));}
    });
}
#[derive(Debug)]
pub(crate) struct PaintedLabel{ pub text:String,pub rect:Rect,pub ink:Rect,pub baseline:f32,pub font:Option<egui::FontId>,clip:Rect }
pub(crate) struct HighlightSnapshot{
    slots:Vec<Sample>,
    components:Vec<ComponentGeometry>,
    targets:Vec<(&'static str,Rect,Rect)>,
    labels:Vec<PaintedLabel>,
    icon_segments:Vec<([egui::Pos2;2],Rect)>,
    unaligned:Vec<(Rect,Rect)>,
}
pub(crate) fn painted_labels(output:&egui::FullOutput,screen:Rect)->Vec<PaintedLabel>{
    fn visit(shape:&egui::Shape,clip:Rect,screen:Rect,out:&mut Vec<PaintedLabel>){
        match shape{
            egui::Shape::Text(text)=>{
                let rect=text.galley.rect.translate(text.pos.to_vec2());
                if rect.intersect(clip).intersect(screen).is_positive()&&!text.galley.text().is_empty(){
                    let baseline=text.pos.y+text.galley.rows.first()
                        .and_then(|row|row.glyphs.first()).map_or(0.0,|glyph|glyph.pos.y);
                    let font=text.galley.job.sections.first().map(|section|section.format.font_id.clone());
                    out.push(PaintedLabel{text:text.galley.text().to_owned(),rect,ink:text.visual_bounding_rect(),baseline,font,clip});
                }
            }
            egui::Shape::Vec(shapes)=>for shape in shapes{visit(shape,clip,screen,out);},
            _=>{}
        }
    }
    let mut out=Vec::new();
    for shape in &output.shapes{visit(&shape.shape,shape.clip_rect,screen,&mut out);}
    out
}
fn painted_icon_segments(output:&egui::FullOutput,screen:Rect)->Vec<([egui::Pos2;2],Rect)>{
    fn visit(shape:&egui::Shape,clip:Rect,screen:Rect,out:&mut Vec<([egui::Pos2;2],Rect)>){
        match shape{
            egui::Shape::LineSegment{points,..}=>{
                let delta=points[1]-points[0];
                // Short diagonal segments are glyph strokes (e.g. chevron/X).
                // Axis-aligned table dividers, cursors and border rules are not.
                if delta.x.abs()>0.5&&delta.y.abs()>0.5&&delta.length()<=40.0
                    &&Rect::from_two_pos(points[0],points[1]).intersect(clip).intersect(screen).is_positive(){
                    out.push((*points,clip));
                }
            }
            egui::Shape::Vec(shapes)=>for shape in shapes{visit(shape,clip,screen,out);},
            _=>{}
        }
    }
    let mut out=Vec::new();
    for shape in &output.shapes{visit(&shape.shape,shape.clip_rect,screen,&mut out);}
    out
}
fn edges_near(a:Rect,b:Rect)->bool{
    [(a.left(),b.left()),(a.right(),b.right()),(a.top(),b.top()),(a.bottom(),b.bottom())]
        .into_iter().all(|(x,y)|x==y||(x-y).abs()<=0.5)
}
/// Measure the final egui pass of each frame. Input time advances without
/// dispatching any click, wheel, keyboard edit, or business operation.
pub(crate) fn highlight_frame(ctx:&egui::Context,screen:Rect,pointer:Option<egui::Pos2>,
    mut draw:impl FnMut(&egui::Context))->HighlightSnapshot{
    let time=ctx.input(|input|input.time)+0.05;
    let events=vec![pointer.map_or(egui::Event::PointerGone,egui::Event::PointerMoved)];
    let output=ctx.run(egui::RawInput{screen_rect:Some(screen),time:Some(time),predicted_dt:0.05,
        events,..Default::default()},|ctx|{
        TRACE.with(|trace|*trace.borrow_mut()=Some(Vec::new()));
        begin_component_geometry();
        HIGHLIGHT_TARGETS.with(|trace|*trace.borrow_mut()=Some(Vec::new()));
        draw(ctx);
    });
    let components=finish_component_geometry(screen);
    assert_independent_control_hits(&components,screen,
        std::thread::current().name().unwrap_or("actual highlight frame"));
    HighlightSnapshot{
        slots:TRACE.with(|trace|trace.borrow_mut().take().unwrap()),
        components,
        targets:HIGHLIGHT_TARGETS.with(|trace|trace.borrow_mut().take().unwrap()),
        labels:painted_labels(&output,screen),
        icon_segments:painted_icon_segments(&output,screen),
        unaligned:painted_text_rects(&output,"Unaligned"),
    }
}
impl HighlightSnapshot{
    /// Only visible hit targets, not structural cards, table frames or rails.
    /// Deduplicate coincident response/slot observations without dropping rows.
    pub(crate) fn pointer_targets(&self,screen:Rect)->Vec<egui::Pos2>{
        let mut result:Vec<egui::Pos2>=Vec::new();
        let components=self.components.iter().filter(|s|matches!(s.role,"button"|"input"|"dropdown"|"checkbox"))
            .map(|s|(s.rect,s.clip));
        let targets=self.targets.iter().map(|(_,rect,clip)|(*rect,*clip));
        let cells=self.slots.iter().filter(|(role,_)|matches!(*role,
            "recipient name"|"recipient address"|"recipient mobile"|"recipient phone"|"recipient note"|
            "item product"|"item quantity"|"item amount"|"freight amount"|
            "catalog data row"|"notice product row"|"settlement order row"|"settlement payment row"))
            .map(|(_,rect)|(*rect,screen));
        for (rect,clip) in components.chain(targets).chain(cells){
            let visible=rect.intersect(clip).intersect(screen);
            if visible.width()<4.0||visible.height()<4.0{continue;}
            let p=visible.center();
            if !result.iter().any(|old|(*old-p).length()<1.0){result.push(p);}
        }
        result
    }
    pub(crate) fn assert_icon_invariant(&self,other:&Self,case:&str){
        let mut used=vec![false;other.icon_segments.len()];
        for (points,clip) in &self.icon_segments{
            let index=other.icon_segments.iter().enumerate().position(|(i,(next,next_clip))|
                !used[i]&&edges_near(*clip,*next_clip)&&
                (points[0]-next[0]).length()<=0.5&&(points[1]-next[1]).length()<=0.5)
                .unwrap_or_else(||panic!("{case}: vector icon segment moved or disappeared: {points:?}"));
            used[index]=true;
        }
    }
    pub(crate) fn assert_invariant(&self,other:&Self,case:&str){
        assert_eq!(self.slots.len(),other.slots.len(),"{case}: layout slot count changed");
        for (index,((role,a),(next,b))) in self.slots.iter().zip(&other.slots).enumerate(){
            assert_eq!(role,next,"{case}: slot identity changed at {index}");
            assert!(edges_near(*a,*b),"{case}: slot {role}[{index}] moved {a:?} -> {b:?}");
        }
        assert_eq!(self.components.len(),other.components.len(),"{case}: component count changed");
        for (index,(a,b)) in self.components.iter().zip(&other.components).enumerate(){
            assert_eq!(a.role,b.role,"{case}: component identity changed at {index}");
            assert!(edges_near(a.rect,b.rect)&&edges_near(a.clip,b.clip),
                "{case}: {}[{index}] allocation/clip changed: {a:?} -> {b:?}",a.role);
        }
        assert_eq!(self.targets.len(),other.targets.len(),"{case}: hit-target count changed");
        for (index,((role,a,clip),(next,b,next_clip))) in self.targets.iter().zip(&other.targets).enumerate(){
            assert_eq!(role,next,"{case}: hit-target identity changed at {index}");
            assert!(edges_near(*a,*b)&&edges_near(*clip,*next_clip),
                "{case}: hit target {role}[{index}] changed {a:?} -> {b:?}");
        }
        // Match repeated labels one-to-one. New overlay/tooltip text may be
        // added, but cannot replace, move, resize or newly clip any old label.
        let mut used=vec![false;other.labels.len()];
        for old in &self.labels{
            let index=other.labels.iter().enumerate().position(|(i,new)|
                !used[i]&&old.text==new.text&&edges_near(old.rect,new.rect)&&edges_near(old.clip,new.clip))
                .unwrap_or_else(||panic!("{case}: painted label moved, disappeared or changed clip: {old:?}"));
            used[index]=true;
        }
    }
}
/// All observed visible targets, every sampled enter/leave frame. The
/// initial settle permits the existing first-mount scrollbar animation only.
pub(crate) fn sweep_highlight_geometry(ctx:&egui::Context,screen:Rect,case:&str,
    mut draw:impl FnMut(&egui::Context)){
    enable_unaligned_diagnostics(ctx);
    let mut baseline=highlight_frame(ctx,screen,None,&mut draw);
    assert_unaligned_warnings_empty(&baseline.unaligned,&format!("{case} initial frame 0"));
    for frame in 1..12{
        baseline=highlight_frame(ctx,screen,None,&mut draw);
        assert_unaligned_warnings_empty(&baseline.unaligned,&format!("{case} initial frame {frame}"));
    }
    let targets=baseline.pointer_targets(screen);
    assert!(!targets.is_empty(),"{case}: no actual highlight hit targets discovered");
    for (index,point) in targets.iter().copied().enumerate(){
        for phase in 0..6{
            let current=highlight_frame(ctx,screen,(phase<3).then_some(point),&mut draw);
            let sample=format!("{case} target {index} {point:?} frame {phase}");
            assert_unaligned_warnings_empty(&current.unaligned,&sample);
            baseline.assert_invariant(&current,&sample);
            baseline.assert_icon_invariant(&current,&sample);
        }
    }
    println!("HIGHLIGHT_GEOMETRY_SWEEP {case}: {} observed hit targets",targets.len());
}
#[cfg(test)]
mod highlight_invariance_detector_tests{
    use super::*;
    #[test]
    fn perimeter_detector_rejects_missing_duplicate_wrong_geometry_role_and_clip(){
        let target=Rect::from_min_size(egui::pos2(50.0,50.0),egui::vec2(160.0,36.0));
        let viewport=target.intersect(Rect::from_min_max(target.min,egui::pos2(target.right(),target.bottom()-8.0)));
        let stroke=egui::Stroke::new(2.0,theme::border_ink(theme::BorderRole::Focus));
        let radius=egui::CornerRadius::same(theme::CONTROL_RADIUS);
        let shape=|rect,ink,kind|egui::Shape::rect_stroke(rect,radius,ink,kind);
        let correct=shape(target,stroke,egui::StrokeKind::Inside);
        let mut baseline=egui::FullOutput::default();
        baseline.shapes.push(egui::epaint::ClippedShape{clip_rect:viewport,shape:correct.clone()});
        assert_eq!(assert_single_input_perimeter(&baseline,target,viewport,Rect::EVERYTHING,Some(stroke)),radius);
        for (label,shapes,clip) in [
            ("missing",vec![],viewport),
            ("duplicate",vec![correct.clone(),correct.clone()],viewport),
            ("expanded",vec![shape(target.expand(1.0),stroke,egui::StrokeKind::Inside)],viewport),
            ("wrong ink",vec![shape(target,egui::Stroke::new(2.0,egui::Color32::WHITE),egui::StrokeKind::Inside)],viewport),
            ("wrong width",vec![shape(target,egui::Stroke::new(1.0,stroke.color),egui::StrokeKind::Inside)],viewport),
            ("outside",vec![shape(target,stroke,egui::StrokeKind::Outside)],viewport),
            ("clipped",vec![correct.clone()],viewport.shrink(2.0)),
            ("over-wide clip",vec![correct.clone()],target),
        ]{
            let mut out=egui::FullOutput::default();
            out.shapes=shapes.into_iter().map(|shape|egui::epaint::ClippedShape{clip_rect:clip,shape}).collect();
            assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(||
                assert_single_input_perimeter(&out,target,viewport,Rect::EVERYTHING,Some(stroke)))).is_err(),
                "perimeter detector accepted {label}");
        }
    }
    #[test]
    #[should_panic(expected="painted label moved")]
    fn detector_rejects_single_frame_text_movement(){
        let ctx=test_context();
        let screen=Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(500.0,300.0));
        let draw=|shift:f32|highlight_frame(&ctx,screen,None,|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                ui.painter().text(egui::pos2(50.0+shift,50.0),egui::Align2::LEFT_TOP,
                    "unchanged label",egui::FontId::proportional(16.0),egui::Color32::WHITE);
            });
        });
        let baseline=draw(0.0);
        baseline.assert_invariant(&draw(2.0),"deliberate one-frame regression");
    }
    #[test]
    #[should_panic(expected="vector icon segment moved")]
    fn detector_rejects_moved_vector_icon(){
        let ctx=test_context();
        let screen=Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(500.0,300.0));
        let draw=|shift:f32|highlight_frame(&ctx,screen,None,|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                ui.painter().line_segment([egui::pos2(50.0+shift,50.0),egui::pos2(56.0+shift,56.0)],
                    egui::Stroke::new(1.0_f32,egui::Color32::WHITE));
            });
        });
        draw(0.0).assert_icon_invariant(&draw(2.0),"deliberate vector shift");
    }
    #[test]
    #[should_panic(expected="allocation/clip changed")]
    fn detector_rejects_component_size_change(){
        let ctx=test_context();
        let screen=Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(500.0,300.0));
        let draw=|width:f32|highlight_frame(&ctx,screen,None,|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                let (rect,_)=ui.allocate_exact_size(egui::vec2(width,36.0),egui::Sense::hover());
                record_component_geometry("button",rect,ui.clip_rect(),None);
            });
        });
        draw(100.0).assert_invariant(&draw(104.0),"deliberate resize");
    }
}
