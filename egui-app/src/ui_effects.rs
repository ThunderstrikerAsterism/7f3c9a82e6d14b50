//! Shared presentation-only effect curves and timing policies.
//! Callers own target identity, accepted model changes, layout, and interaction.
//! No effect may commit a business action or alter a control's hit rectangle.
use eframe::egui::{self,Color32,Context};
use std::time::Duration;

/// Local presentation preference; evidence and business feedback are never disabled.
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq)]
pub(crate) enum EffectLevel{
    #[default]
    Normal,
    Simple,
    Off,
}
impl EffectLevel{
    pub(crate) const ALL:[Self;3]=[Self::Normal,Self::Simple,Self::Off];
    pub(crate) fn label(self)->&'static str{
        match self{Self::Normal=>"일반",Self::Simple=>"간소화",Self::Off=>"사용 안 함"}
    }
    pub(crate) fn key(self)->&'static str{
        match self{Self::Normal=>"normal",Self::Simple=>"simple",Self::Off=>"off"}
    }
    pub(crate) fn from_key(key:&str)->Self{
        match key.trim(){"simple"=>Self::Simple,"off"=>Self::Off,_=>Self::Normal}
    }
}
fn level_id()->egui::Id{egui::Id::new("ui-effect-level")}
pub(crate) fn level(ctx:&Context)->EffectLevel{
    ctx.data(|data|data.get_temp::<EffectLevel>(level_id())).unwrap_or_default()
}
pub(crate) fn set_level(ctx:&Context,value:EffectLevel){
    if level(ctx)!=value{reset_recipient_slide(ctx);}
    ctx.data_mut(|data|data.insert_temp(level_id(),value));
    ctx.request_repaint();
}
pub(crate) fn full_motion(ctx:&Context)->bool{level(ctx)==EffectLevel::Normal}

/// A monitor scale change invalidates a captured animation frame. This
/// exact discriminator is not a measurement or a layout coordinate.
pub(crate) fn cached_paint_scale_key(ui:&egui::Ui)->u32{
    ui.pixels_per_point().to_bits()
}

// Distinct approved timing profiles, not a single universal hover delay.
pub(crate) const SOURCE_LINK_ENTER:Duration=Duration::from_millis(50);
pub(crate) const SOURCE_LINK_EXIT:Duration=Duration::from_millis(150);
pub(crate) const ORDER_PREVIEW_ENTER:Duration=Duration::from_millis(400);
pub(crate) const ORDER_PREVIEW_EXIT:Duration=Duration::from_millis(150);
// Draft recipient highlighting is independent of opening the entire card.
pub(crate) const DRAFT_RECIPIENT_HOVER:Duration=Duration::from_millis(250);
pub(crate) const ORDER_ROW_ENTER:Duration=Duration::from_millis(100);
pub(crate) const ORDER_ROW_EXIT:Duration=Duration::from_millis(150);
pub(crate) const NAVIGATION_FEEDBACK_SECONDS:f64=0.7;

/// Normalized linear progress. Motion durations are positive by construction.
pub(crate) fn progress(now:f64,started:f64,duration:f64)->f32{
    if duration<=0.0{return 1.0;}
    ((now-started)/duration).clamp(0.0,1.0) as f32
}
pub(crate) fn ease_out_cubic(t:f32)->f32{
    let t=t.clamp(0.0,1.0);
    1.0-(1.0-t).powi(3)
}
pub(crate) fn ease_lerp(a:f32,b:f32,t:f32)->f32{
    a+(b-a)*ease_out_cubic(t)
}

#[derive(Clone,Copy)]
struct VisibilityMotion{since:f64,from:f32,visible:bool}

fn visibility_value(motion:VisibilityMotion,now:f64,enter:f64,leave:f64)->f32{
    let to=if motion.visible{1.0}else{0.0};
    let duration=if motion.visible{enter}else{leave};
    ease_lerp(motion.from,to,progress(now,motion.since,duration))
}

fn conditional_visibility(ui:&egui::Ui,id:impl std::hash::Hash,visible:bool,enter:f64,leave:f64)->f32{
    let id=ui.make_persistent_id(id);
    let now=ui.input(|input|input.time);
    let target=if visible{1.0}else{0.0};
    let animate=full_motion(ui.ctx());
    let value=ui.ctx().data_mut(|data|{
        let state=data.get_temp_mut_or_insert_with(id,||VisibilityMotion{since:now,from:target,visible});
        if !animate{
            *state=VisibilityMotion{since:now,from:target,visible};
            return target;
        }
        if state.visible!=visible{
            *state=VisibilityMotion{since:now,from:visibility_value(*state,now,enter,leave),visible};
        }
        visibility_value(*state,now,enter,leave)
    });
    if (value-target).abs()>f32::EPSILON{ui.ctx().request_repaint();}
    value
}

// Translate/alpha the paint only, never scale, clip to a changing row,
// or move a hit target. Exiting controls are not interactive.
fn conditional_paint<R>(ui:&mut egui::Ui,active:bool,opacity:f32,offset:egui::Vec2,
    draw:impl FnOnce(&mut egui::Ui)->R)->R{
    let settled=active&&opacity>=1.0;
    let ctx=ui.ctx().clone();
    let layer=ui.layer_id();
    let viewport=ui.clip_rect();
    let parent_opacity=ui.opacity();
    let start=ctx.graphics_mut(|graphics|graphics.entry(layer).next_idx());
    let result=ui.scope(|motion|{
        if !settled{
            motion.disable();
            // Remove only the disabled alpha that we added. Existing parent
            // opacity is retained, and input stays locked throughout motion.
            motion.set_opacity(parent_opacity);
        }
        draw(motion)
    }).inner;
    if settled{return result;}
    ctx.graphics_mut(|graphics|{
        let list=graphics.entry(layer);
        let end=list.next_idx();
        for index in start.0..end.0{
            list.mutate_shape(egui::layers::ShapeIdx(index),|entry|{
                entry.shape.translate(offset);
                entry.clip_rect=entry.clip_rect.translate(offset).intersect(viewport);
                fade_paint_shape(&mut entry.shape,opacity);
            });
        }
    });
    result
}

// Approved compact timing shared by one-line controls and secondary actions.
const COMPACT_REVEAL_ENTER:f64=0.30;
const COMPACT_REVEAL_EXIT:f64=0.20;

fn panel_motion(amount:f32)->(f32,f32){
    const ROOM:f32=0.48;
    ((amount/ROOM).clamp(0.0,1.0),((amount-ROOM)/(1.0-ROOM)).clamp(0.0,1.0))
}

/// Open space first, then reveal a full-size row. Reverse that order on exit,
/// so adjacent rows never move across partially visible text or controls.
pub(crate) fn conditional_panel_row(ui:&mut egui::Ui,id:impl std::hash::Hash,visible:bool,
    reserved_height:f32,draw:impl FnOnce(&mut egui::Ui)){
    let amount=conditional_visibility(ui,id,visible,COMPACT_REVEAL_ENTER,COMPACT_REVEAL_EXIT);
    let (space,ink)=panel_motion(amount);
    if ink>0.0{
        conditional_paint(ui,visible,ink,egui::vec2(0.0,-4.0*(1.0-ink)),draw);
    }else if space>0.0{
        ui.add_space(reserved_height*space);
    }
}

#[cfg(test)]
#[test]
fn conditional_panel_never_draws_into_partially_open_space(){
    for step in 0..=100{
        let (space,ink)=panel_motion(step as f32/100.0);
        assert!(ink==0.0||space==1.0);
    }
    assert_eq!(panel_motion(0.0),(0.0,0.0));
    assert_eq!(panel_motion(1.0),(1.0,1.0));
    let entering=VisibilityMotion{since:0.0,from:0.0,visible:true};
    let middle=visibility_value(entering,0.1,0.5,0.24);
    let exiting=VisibilityMotion{since:0.1,from:middle,visible:false};
    assert_eq!(visibility_value(exiting,0.1,0.5,0.24),middle);
    assert!(visibility_value(exiting,0.4,0.5,0.24)<f32::EPSILON);
}

/// The approved category motion length, independent of which tree hosts it.
pub(crate) fn category_motion_ms(depth:usize)->f64{
    (450+depth.saturating_sub(1).min(4)*150).min(1000) as f64
}

/// One-shot quadratic decay on the existing egui frame clock. The caller
/// decides when an accepted change starts/cancels the deadline.
pub(crate) fn fade_out_quadratic(ctx:&Context,until:&mut Option<f64>,now:f64,duration:f64)->f32{
    if !full_motion(ctx){*until=None;return 0.0;}
    let remaining=until.map(|end|((end-now)/duration).clamp(0.0,1.0) as f32).unwrap_or(0.0);
    if remaining>0.0{ctx.request_repaint();}
    else{*until=None;}
    remaining*remaining
}

/// Blend only the supplied semantic colors. Theme retains palette ownership.
pub(crate) fn blend_color(rest:Color32,accent:Color32,strength:f32)->Color32{
    Color32::from(egui::lerp(egui::Rgba::from(rest)..=egui::Rgba::from(accent),strength))
}

const ORDER_DISCLOSURE_SECONDS:f32=0.5;
const SIMPLE_REVEAL_SECONDS:f64=0.15;

pub(crate) fn question_reveal_seconds(level:EffectLevel)->f64{
    match level{
        EffectLevel::Normal=>0.24,
        EffectLevel::Simple=>SIMPLE_REVEAL_SECONDS,
        EffectLevel::Off=>0.0,
    }
}

#[derive(Clone,Copy)]
struct DisclosureMotion{open:bool,level:EffectLevel,started:Option<f64>}

fn disclosure_opacity(ctx:&Context,id:egui::Id,open:bool)->f32{
    let level=level(ctx);
    let now=ctx.input(|input|input.time);
    let opacity=ctx.data_mut(|data|{
        let state=data.get_temp_mut_or_insert_with(id.with("disclosure-opacity"),
            ||DisclosureMotion{open,level,started:None});
        if level!=EffectLevel::Simple||state.level!=level||!open{state.started=None;}
        else if !state.open{state.started=Some(now);}
        state.open=open;
        state.level=level;
        let t=state.started.map_or(1.0,|start|progress(now,start,SIMPLE_REVEAL_SECONDS));
        if t>=1.0{state.started=None;}
        ease_out_cubic(t)
    });
    if opacity<1.0{ctx.request_repaint();}
    opacity
}

/// One-shot entrance for an available interview action. The caller is
/// in charge of layout; this changes only the button paint.
pub(crate) fn interview_action_opacity(ui:&egui::Ui,salt:&str,visible:bool)->f32{
    let id=ui.make_persistent_id(salt);
    let level=level(ui.ctx());
    let duration=question_reveal_seconds(level);
    let now=ui.input(|input|input.time);
    let frame=ui.ctx().cumulative_frame_nr();
    let opacity=ui.data_mut(|data|{
        let previous=data.get_temp::<(u64,bool,EffectLevel,Option<f64>)>(id)
            .filter(|previous|frame.saturating_sub(previous.0)<=1);
        let mut started=if visible&&duration>0.0{
            match previous{
                None|Some((_,false,_,_))=>Some(now),
                Some((_,true,old_level,started)) if old_level==level=>started,
                _=>None,
            }
        }else{None};
        let t=started.map_or(1.0,|start|progress(now,start,duration));
        if t>=1.0{started=None;}
        data.insert_temp(id,(frame,visible,level,started));
        ease_out_cubic(t)
    });
    if opacity<1.0{ui.ctx().request_repaint();}
    opacity
}

#[cfg(test)]
#[test]
fn interview_action_appearance_respects_modes_and_settles_without_restarting(){
    for level in EffectLevel::ALL{
        let ctx=Context::default();
        set_level(&ctx,level);
        let draw=|time,visible|{
            let mut alpha=1.0;
            let _=ctx.run(egui::RawInput{time:Some(time),..Default::default()},|ctx|{
                egui::CentralPanel::default().show(ctx,|ui|{
                    alpha=interview_action_opacity(ui,"appearance-test",visible);
                });
            });
            alpha
        };
        assert_eq!(draw(0.0,false),1.0);
        let first=draw(0.01,true);
        let middle=draw(0.08,true);
        if level==EffectLevel::Off{assert_eq!((first,middle),(1.0,1.0));}
        else{assert_eq!(first,0.0);assert!(middle>0.0&&middle<1.0);}
        assert_eq!(draw(0.5,true),1.0);
        assert_eq!(draw(0.6,true),1.0);
        assert_eq!(draw(0.7,false),1.0);
        assert_eq!(draw(0.8,true),if level==EffectLevel::Off{1.0}else{0.0});
    }
}

/// Apply opacity to this draw only. Never disable, move, clip, or duplicate
/// the controls; in particular, their widget IDs and focus stay unchanged.
pub(crate) fn reveal_paint<R>(ui:&mut egui::Ui,render:impl FnOnce(&mut egui::Ui)->(R,f32))->R{
    let ctx=ui.ctx().clone();
    let layer=ui.layer_id();
    let start=ctx.graphics_mut(|graphics|graphics.entry(layer).next_idx());
    let (result,opacity)=render(ui);
    if opacity>=1.0{return result;}
    ctx.graphics_mut(|graphics|{
        let list=graphics.entry(layer);
        let end=list.next_idx();
        for index in start.0..end.0{
            list.mutate_shape(egui::layers::ShapeIdx(index),|entry|
                fade_paint_shape(&mut entry.shape,opacity));
        }
    });
    result
}

/// Full motion retains the existing height transition. Simple motion reserves
/// the entire body on the first frame and only fades its content on opening.
/// Off and hover-only preview bodies are immediate.
pub(crate) fn disclosure_body(ui:&mut egui::Ui,id:egui::Id,open:bool,preview:bool,
    render:impl FnOnce(&mut egui::Ui)){
    if preview{
        if open{render(ui);}
        return;
    }
    let opacity=disclosure_opacity(ui.ctx(),id,open);
    let mut state=egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(),id,open);
    state.set_open(open);
    if level(ui.ctx())==EffectLevel::Normal{
        let ctx=ui.ctx().clone();
        let previous=ctx.style().animation_time;
        // Limit the timing change to this native collapse body.
        ctx.style_mut(|style|style.animation_time=ORDER_DISCLOSURE_SECONDS);
        let _=state.show_body_unindented(ui,|ui|{
            ctx.style_mut(|style|style.animation_time=previous);
            render(ui);
        });
        ctx.style_mut(|style|style.animation_time=previous);
    }else{
        // Keep native state synchronized so switching back to Normal never
        // animates a change the user already made in another effect mode.
        let _=ui.ctx().animate_bool_with_time(id,open,0.0);
        state.store(ui.ctx());
        if open&&opacity<1.0{reveal_paint(ui,|ui|(render(ui),opacity));}
        else if open{render(ui);}
    }
}

#[cfg(test)]
#[test]
fn disclosure_modes_preserve_focus_and_only_normal_changes_height_across_frames(){
    let id=egui::Id::new("disclosure-effect-test");
    let focus=egui::Id::new("disclosure-effect-focus");
    let marker=Color32::from_rgb(21,117,83);
    for level in EffectLevel::ALL{
        let ctx=Context::default();
        set_level(&ctx,level);
        let mut text=String::new();
        let mut draw=|time,open,preview,focus_now|{
            let mut after=egui::Rect::NOTHING;
            let mut body=None;
            let out=ctx.run(egui::RawInput{time:Some(time),screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(1920.0,1080.0))),..Default::default()},|ctx|{
                egui::CentralPanel::default().show(ctx,|ui|{
                    let render=|ui:&mut egui::Ui|{
                        let (rect,_)=crate::ui_layout::geometry::SharedAllocationExt::shared_allocate_exact_size(ui,egui::vec2(100.0,100.0),egui::Sense::hover());
                        ui.painter().rect_filled(rect,0.0,marker);
                        body=Some(rect);
                    };
                    disclosure_body(ui,id,open,preview,render);
                    let editor=crate::input::singleline_editor(&mut text,egui::TextStyle::Body,ui.spacing().text_edit_width,egui::Align::Min,egui::Margin::symmetric(4,2)); after=ui.add(editor.id(focus)).rect;
                    if focus_now{ui.memory_mut(|memory|memory.request_focus(focus));}
                });
            });
            assert!(ctx.memory(|memory|memory.has_focus(focus)));
            let painted=body.and_then(|rect|out.shapes.iter().find_map(|entry|match &entry.shape{
                egui::Shape::Rect(shape) if shape.rect==rect=>Some(shape.fill),
                _=>None,
            }));
            (after,painted)
        };
        let closed=draw(0.0,false,false,true).0;
        let first=draw(0.01,true,false,false);
        let middle=draw(0.07,true,false,false);
        let mid_normal=draw(0.25,true,false,false);
        let open=draw(0.55,true,false,false);
        let closing=draw(1.01,false,false,false);
        let settled=draw(2.0,false,false,false);
        assert_eq!(settled.0,closed);
        assert!(open.0.top()>closed.top());
        match level{
            EffectLevel::Normal=>{
                assert!(first.0.top()<mid_normal.0.top());
                assert!(mid_normal.0.top()<open.0.top());
                assert!(closing.0.top()>closed.top());
                assert_eq!(ctx.style().animation_time,Context::default().style().animation_time);
            }
            EffectLevel::Simple=>{
                assert_eq!(first.0,open.0);
                assert_eq!(middle.0,open.0);
                assert_eq!(first.1,None);
                assert!(middle.1.is_some_and(|fill|fill!=marker&&fill.a()>0));
                assert_eq!(open.1,Some(marker));
                assert_eq!(closing,(closed,None));
            }
            EffectLevel::Off=>{
                assert_eq!(first,open);
                assert_eq!(middle,open);
                assert_eq!(open.1,Some(marker));
                assert_eq!(closing,(closed,None));
            }
        }
        assert_eq!(draw(2.1,true,true,false).1,Some(marker),"hover previews never fade");
        assert_eq!(draw(2.2,false,true,false),(closed,None));
    }
}

/// Fixed-viewport recipient transition. The previous page is a paint-only
/// snapshot, never a second executable worksheet or editable model.
const RECIPIENT_SLIDE_SECONDS:f64=0.22;
const RECIPIENT_SLIDE_DISTANCE:f32=12.0;
#[derive(Clone)]
pub(crate) struct SlideTarget{
    pub group:String,
    pub recipient:String,
    pub index:usize,
    pub card_index:Option<usize>,
    pub preview:bool,
    pub linked:bool,
}
#[derive(Clone,Copy)]
struct SlideMotion{started:f64,direction:f32}
#[derive(Clone,Default)]
struct RecipientSlide{
    target:Option<SlideTarget>,
    motion:Option<SlideMotion>,
    generation:u64,
    navigate:bool,
    captured:bool,
}
#[derive(Clone,Copy)]
pub(crate) struct SlideFrame{
    generation:u64,
    direction:f32,
    progress:f32,
    capture:bool,
}
impl SlideFrame{
    fn active(self)->bool{self.capture&&self.progress<1.0}
    pub(crate) fn lock_input(self,ui:&mut egui::Ui){
        if self.active(){
            ui.visuals_mut().disabled_alpha=1.0;
            ui.disable();
        }
    }
}
#[derive(Clone,Copy,Hash)]
pub(crate) enum SlidePane{Recipient,Goods}
#[derive(Clone)]
struct PaintSnapshot{
    rect:egui::Rect,
    scale_key:u32,
    shapes:std::sync::Arc<[egui::epaint::ClippedShape]>,
}
#[derive(Clone,Default)]
struct SlidePaint{
    generation:u64,
    current:Option<PaintSnapshot>,
    outgoing:Option<PaintSnapshot>,
}
fn slide_id()->egui::Id{egui::Id::new("reception-recipient-slide")}
fn pane_id(pane:SlidePane)->egui::Id{slide_id().with(pane)}
pub(crate) fn reset_recipient_slide(ctx:&Context){
    ctx.data_mut(|data|{
        data.remove::<RecipientSlide>(slide_id());
        for pane in [SlidePane::Recipient,SlidePane::Goods]{
            data.remove::<SlidePaint>(pane_id(pane));
        }
    });
}
pub(crate) fn mark_recipient_navigation(ctx:&Context){
    if full_motion(ctx){
        ctx.data_mut(|data|data.get_temp_mut_or_default::<RecipientSlide>(slide_id()).navigate=true);
    }
    ctx.request_repaint();
}
/// Called once for the resolved visible target, shared by both detail panes.
/// No transition for first display, direct evidence hover, or an active editor.
pub(crate) fn begin_recipient_slide(ctx:&Context,target:Option<SlideTarget>,allowed:bool)->SlideFrame{
    let now=ctx.input(|i|i.time);
    if !full_motion(ctx){
        return SlideFrame{generation:0,direction:1.0,progress:1.0,capture:false};
    }
    let capture=allowed&&target.is_some();
    let frame=ctx.data_mut(|data|{
        let state=data.get_temp_mut_or_default::<RecipientSlide>(slide_id());
        let navigation=std::mem::take(&mut state.navigate);
        let changed=match (&state.target,&target){
            (Some(old),Some(next))=>old.group!=next.group||old.recipient!=next.recipient,
            (None,None)=>false,
            _=>true,
        };
        if changed{
            state.generation=state.generation.wrapping_add(1);
            state.motion=match (&state.target,&target){
                (Some(old),Some(next)) if capture && state.captured &&
                    (navigation||(!old.linked&&!next.linked)) &&
                    (old.group==next.group||old.preview||next.preview||navigation)=>{
                    let direction=if old.group==next.group{
                        if next.index>=old.index{1.0}else{-1.0}
                    }else if let (Some(a),Some(b))=(old.card_index,next.card_index){
                        if b>=a{1.0}else{-1.0}
                    }else if next.preview{1.0}else{-1.0};
                    Some(SlideMotion{started:now,direction})
                }
                _=>None,
            };
        }
        state.target=target;
        state.captured=capture;
        if !capture{state.motion=None;}
        let (direction,progress)=if let Some(motion)=state.motion{
            let t=progress(now,motion.started,RECIPIENT_SLIDE_SECONDS);
            if t>=1.0{state.motion=None;}
            (motion.direction,t)
        }else{(1.0,1.0)};
        SlideFrame{generation:state.generation,direction,progress,capture}
    });
    if frame.active(){ctx.request_repaint();}
    frame
}
fn same_view(snapshot:&PaintSnapshot,rect:egui::Rect,scale_key:u32)->bool{
    snapshot.rect==rect&&snapshot.scale_key==scale_key
}
/// Paint-only fade using the same color transform as egui's Painter.
/// Preserve placeholder glyph colors and the original cached shapes.
pub(crate) fn fade_paint_shape(shape:&mut egui::Shape,opacity:f32){
    if opacity<=0.0{*shape=egui::Shape::Noop;}
    else if opacity<1.0{
        egui::epaint::shape_transform::adjust_colors(shape,move |color|{
            if *color!=Color32::PLACEHOLDER{*color=color.gamma_multiply(opacity);}
        });
    }
}
/// Render the actual worksheet once at its unchanged layout and hit rectangles.
/// During motion it is noninteractive. A short directional fade-through
/// avoids full-width travel and overlapping old/new text. The original
/// viewport still clips every translated primitive.
pub(crate) fn recipient_slide_body(ui:&mut egui::Ui,frame:SlideFrame,pane:SlidePane,
    render:impl FnOnce(&mut egui::Ui)){
    let ctx=ui.ctx().clone();
    let id=pane_id(pane);
    if !frame.capture{
        ctx.data_mut(|data|data.remove::<SlidePaint>(id));
        render(ui);
        return;
    }
    let rect=ui.available_rect_before_wrap().intersect(ui.clip_rect());
    // Invalidate cached paint when DPI changes; never use DPI for layout.
    let scale_key=cached_paint_scale_key(ui);
    let layer=ui.layer_id();
    let outgoing=ctx.data_mut(|data|{
        let history=data.get_temp_mut_or_default::<SlidePaint>(id);
        if history.generation!=frame.generation{
            history.generation=frame.generation;
            history.outgoing=if frame.active(){
                history.current.take().filter(|s|same_view(s,rect,scale_key))
            }else{None};
        }
        if !frame.active()||history.outgoing.as_ref().is_some_and(|s|!same_view(s,rect,scale_key)){
            history.outgoing=None;
        }
        history.outgoing.clone()
    });
    frame.lock_input(ui);
    let start=ctx.graphics_mut(|g|g.entry(layer).next_idx());
    render(ui);
    let (end,shapes)=ctx.graphics(|g|{
        let list=g.get(layer);
        let end=list.map_or(start,|l|l.next_idx());
        let shapes:std::sync::Arc<[egui::epaint::ClippedShape]>=list.map(|l|
            l.all_entries().skip(start.0).take(end.0-start.0).cloned().collect::<Vec<_>>().into()
        ).unwrap_or_else(||Vec::new().into());
        (end,shapes)
    });
    ctx.data_mut(|data|{
        data.get_temp_mut_or_default::<SlidePaint>(id).current=Some(PaintSnapshot{rect,scale_key,shapes});
    });
    let Some(old)=outgoing else{return;};
    let distance=RECIPIENT_SLIDE_DISTANCE.min(rect.width().max(0.0)*0.05);
    // Fade the old page away before revealing the new one. Both phases
    // share the same frame clock; no extra dwell or additional animation.
    let out=(frame.progress*2.0).clamp(0.0,1.0);
    let enter=(frame.progress*2.0-1.0).clamp(0.0,1.0);
    let incoming=egui::vec2(frame.direction*distance*(1.0-ease_out_cubic(enter)),0.0);
    let leaving=egui::vec2(-frame.direction*distance*ease_out_cubic(out),0.0);
    ctx.graphics_mut(|g|{
        let list=g.entry(layer);
        for index in start.0..end.0{
            list.mutate_shape(egui::layers::ShapeIdx(index),|entry|{
                entry.shape.translate(incoming);
                fade_paint_shape(&mut entry.shape,enter);
                entry.clip_rect=entry.clip_rect.intersect(rect).translate(incoming).intersect(rect);
            });
        }
        if out<1.0{
            for entry in old.shapes.iter(){
                let clip=entry.clip_rect.intersect(rect).translate(leaving).intersect(rect);
                if clip.is_positive(){
                    let mut shape=entry.shape.clone();
                    shape.translate(leaving);
                    fade_paint_shape(&mut shape,1.0-out);
                    list.add(clip,shape);
                }
            }
        }
    });
}
