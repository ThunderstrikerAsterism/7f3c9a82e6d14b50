//! Unified, layout-free transient feedback for BANDO HUB egui.
//! Never use this for empty/loading/dirty states or decisions that require a modal.
//! All coordinates are egui logical points, not OS/device pixels.

use crate::ui_layout::geometry::SharedUiClipExt as _;
use crate::ui_layout::geometry::SharedAllocationExt as _;
use crate::ui_layout::geometry::AlignedUiBuilderExt as _;
use std::{collections::HashMap, time::{Duration, Instant}};
use crate::ui_layout::geometry::UiWidthPolicyExt;
use eframe::egui::{
    self, Context, Id, Pos2, Rect, Response, Sense, Stroke, Vec2,
};
use crate::{theme, typography, ui_effects::{self, EffectLevel}};

const NOTICE_ID: &str = "bando-shared-floating-notice";
const MAX_WIDTH: f32 = 366.0;
const MIN_HEIGHT: f32 = 86.0;
const APPEAR_SECONDS: f64 = 0.5;
const FADE_OUT_SECONDS: f64 = 0.25;
const APPEAR_LIFT: f32 = 8.0;
const SCREEN_MARGIN: f32 = 10.0;
const ANCHOR_GAP: f32 = theme::SPACE_8;
const FLOATING_NOTICE_PADDING_X: i8 = 18;
const FLOATING_NOTICE_PADDING_Y: i8 = theme::SPACE_16 as i8;
const FLOATING_NOTICE_ICON_SIZE: f32 = 22.0;
const FLOATING_NOTICE_CLOSE_HIT_SIZE: f32 = 20.0;
const FLOATING_NOTICE_POINTER_HALF_WIDTH: f32 = 6.0;
const FLOATING_NOTICE_POINTER_HEIGHT: f32 = 7.0;
const FLOATING_NOTICE_SHADOW_OFFSET: [i8;2] = [0,3];
const FLOATING_NOTICE_SHADOW_BLUR: u8 = 8;
const FLOATING_NOTICE_SHADOW_ALPHA: u8 = 80;
const ANCHOR_VALID_FOR: Duration = Duration::from_secs(45);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone { Success, Info, Validation, Error }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AnchorKind { Caret, Action, Section }

#[derive(Clone)]
pub struct Anchor {
    owner:Option<egui::LayerId>,
    at: Pos2,
    below: Pos2,
    page: &'static str,
    page_epoch:u64,
    created: Instant,
    kind: AnchorKind,
}

#[derive(Clone)]
struct Notice {
    owner:Option<egui::LayerId>,
    message: String,
    tone: Tone,
    source: &'static str,
    at: Pos2,
    below: Pos2,
    kind: AnchorKind,
    shown_at: Option<f64>,
    dismissed_at: Option<f64>,
}

#[derive(Clone,Copy)]
struct ElementOrigin{rect:Rect,owner:Option<egui::LayerId>}

#[derive(Default, Clone)]
struct State {
    page: &'static str,
    anchors: HashMap<&'static str, Anchor>,
    sections: HashMap<&'static str, Anchor>,
    page_epoch:u64,
    seen: HashMap<&'static str, String>,
    active: Option<Notice>,
    // Transient option-click origin for the currently open shared dropdown.
    // It is never carried to a later frame or a different user action.
    dropdown_selected_trigger: Option<ElementOrigin>,
    last_element: Option<ElementOrigin>,
}

fn with_state<R>(ctx: &Context, f: impl FnOnce(&mut State) -> R) -> R {
    let id = Id::new(NOTICE_ID);
    ctx.data_mut(|data| {
        let mut state = data.get_temp::<State>(id).unwrap_or_default();
        let result = f(&mut state);
        data.insert_temp(id, state);
        result
    })
}

/// Call once at the beginning of each frame. Do not carry an anchor from one
/// management page to another; a delayed result must not point to unrelated UI.
pub fn begin_page(ctx: &Context, page: &'static str) {
    crate::overlay::clear_popup_trigger(ctx);
    with_state(ctx, |state| {
        // One-shot UI dispatch information is valid for the click frame only.
        // An uncommitted filter choice must not relocate a later button notice.
        state.dropdown_selected_trigger = None;
        state.last_element = None;
        if state.page != page {
            state.page = page;
            state.anchors.clear();
            state.sections.clear();
            state.page_epoch=state.page_epoch.wrapping_add(1);
            // Keep per-signal dedupe state when navigating. Managers may retain
            // their last success String; revisiting a page must not replay it.
            state.active = None;
        }
    });
}

#[cfg(test)]
fn record(ctx: &Context, source: &'static str, at: Pos2, kind: AnchorKind) {
    record_element(ctx,source,Rect::from_min_max(at,at),kind);
}
fn record_element(ctx:&Context,source:&'static str,rect:Rect,kind:AnchorKind){
    record_origin(ctx,source,ElementOrigin{rect,owner:crate::overlay::modal_scope(ctx)},kind);
}
fn record_origin(ctx:&Context,source:&'static str,origin:ElementOrigin,kind:AnchorKind){
    let rect=origin.rect;
    with_state(ctx,|state|{
        let anchor=Anchor{owner:origin.owner,at:rect.center_top(),below:rect.center_bottom(),page:state.page,page_epoch:state.page_epoch,created:Instant::now(),kind};
        if kind==AnchorKind::Section{state.sections.insert(source,anchor);}
        else{state.anchors.insert(source,anchor);}
        // A new explicit action can replace a prior, persistent failure.
        if kind == AnchorKind::Action &&
            state.active.as_ref().is_some_and(|n| n.source == source) {
            state.active = None;
        }
    });
}

/// Record the original click *when it happens*, not after async Rust finishes.
pub fn clicked(ctx: &Context, source: &'static str, response: &Response) {
    if !response.clicked() { return; }
    action_response(ctx,source,response);
}

pub fn action_response(ctx:&Context,source:&'static str,response:&Response){
    let origin=response_origin(response);
    remember_origin(ctx,origin);
    record_origin(ctx,source,origin,AnchorKind::Action);
}
fn response_origin(response:&Response)->ElementOrigin{
    ElementOrigin{rect:response.rect,owner:crate::overlay::response_owner(response)}
}
fn remember_origin(ctx:&Context,origin:ElementOrigin){
    if origin.rect.is_positive(){with_state(ctx,|s|s.last_element=Some(origin));}
}
/// Custom buttons may use a release hit-test instead of Response::clicked.
pub fn action_rect(ctx:&Context,source:&'static str,rect:Rect){
    remember_element(ctx,rect);
    record_element(ctx,source,rect,AnchorKind::Action);
}
/// Shared widgets register actual interactions, never hover or pointer motion.
pub fn remember_element(ctx:&Context,rect:Rect){
    if rect.is_positive(){
        let owner=crate::overlay::modal_scope(ctx);
        with_state(ctx,|state|state.last_element=Some(ElementOrigin{rect,owner}));
    }
}
pub fn remember_response(ctx:&Context,response:&Response){
    if response.clicked() || response.changed(){remember_origin(ctx,response_origin(response));}
}
pub fn capture_origin(ctx:&Context,source:&'static str)->Option<Anchor>{
    with_state(ctx,|s|s.anchors.get(source).filter(|a|
        a.page_epoch==s.page_epoch && a.created.elapsed()<=ANCHOR_VALID_FOR).cloned())
}
pub fn inherit_origin(ctx:&Context,from:&'static str,to:&'static str){
    let origin=capture_origin(ctx,from);
    with_state(ctx,|s|{if let Some(a)=origin{s.anchors.insert(to,a);}
        else{s.anchors.remove(to);}});
}

#[cfg(test)]
fn dropdown_popup_trigger(ctx:&Context,trigger:Rect){
    crate::overlay::set_popup_trigger_for_test(ctx,trigger);
}

/// A selected common option reserves its parent dropdown's anchor for the
/// NEXT action dispatch in THIS frame. Pure filter choices have no dispatch;
/// begin_page clears their unused anchor at the next frame.
pub fn dropdown_option_selected(ctx: &Context) {
    let origin=crate::overlay::popup_trigger_origin(ctx).map(|(rect,owner)|ElementOrigin{rect,owner});
    with_state(ctx, |state| { state.dropdown_selected_trigger=origin; });
}

/// For jobs dispatched by several nested buttons that share an async receiver.
/// Prefer the initiating dropdown trigger when a shared option was selected;
/// otherwise use the actual shared widget interacted with in this frame.
/// If no element is known, fall back to the feature section, never the mouse.
pub fn dispatch_pointer(ctx: &Context, source: &'static str) {
    let selected=with_state(ctx,|state|state.dropdown_selected_trigger.take().or(state.last_element));
    if let Some(origin)=selected{record_origin(ctx,source,origin,AnchorKind::Action);}
    else{with_state(ctx,|state|{state.anchors.remove(source);});}
}

/// Preserve existing caller API; anchor to the input element, not its caret.
pub fn sized_text_caret(
    ui:&egui::Ui,source:&'static str,response:&Response,
    _value:&str,_font:egui::FontId,_centered:bool,_horizontal_padding:f32,
){
    if response.changed() || response.gained_focus() || response.clicked(){
        let origin=response_origin(response);
        remember_origin(ui.ctx(),origin);
        record_origin(ui.ctx(),source,origin,AnchorKind::Caret);
    }
    if response.changed(){
        with_state(ui.ctx(),|state|{
            if state.active.as_ref().is_some_and(|n|n.source==source){state.active=None;}
        });
    }
}
pub fn text_edit_caret(
    ctx:&Context,source:&'static str,output:&egui::widgets::text_edit::TextEditOutput,
){
    let response=&output.response;
    if response.changed() || response.gained_focus() || response.clicked(){
        let origin=response_origin(response);
        remember_origin(ctx,origin);
        record_origin(ctx,source,origin,AnchorKind::Caret);
    }
}

/// Contextual automatic processing. Never show unrelated background successes
/// on the current page: the caller must supply a visible functional region.
pub fn section(ctx: &Context, source: &'static str, region: Rect) {
    record_element(ctx,source,region,AnchorKind::Section);
}

fn fallback(ctx: &Context) -> Pos2 {
    let bounds = ctx.content_rect();
    Pos2::new((bounds.right() - 180.0).max(bounds.left() + 16.0), bounds.top() + 100.0)
}

/// Clear only this action's transient feedback, not unrelated notices.
pub(crate) fn clear_source(ctx:&Context,source:&'static str){
    with_state(ctx,|state|{
        if state.active.as_ref().is_some_and(|notice|notice.source==source){state.active=None;}
        state.anchors.remove(source);
    });
}

pub fn publish(ctx: &Context, source: &'static str, tone: Tone, message: impl Into<String>) {
    publish_from(ctx,source,tone,message,None);
}
/// A captured operation origin is immutable, even if later clicks occur.
pub fn publish_from(ctx:&Context,source:&'static str,tone:Tone,
    message:impl Into<String>,origin:Option<&Anchor>){
    let message = message.into();
    if message.trim().is_empty() { return; }
    let fallback_anchor = fallback(ctx);
    with_state(ctx, |state| {
        if origin.is_some_and(|a|a.page!=state.page||a.page_epoch!=state.page_epoch){return;}
        let anchor=origin.or_else(||state.anchors.get(source).filter(|a|
            a.page==state.page && a.page_epoch==state.page_epoch &&
            a.created.elapsed()<=ANCHOR_VALID_FOR
        )).or_else(||state.sections.get(source));
        let owner=anchor.and_then(|a|a.owner);
        let (at,below,kind)=anchor.map(|a|(a.at,a.below,a.kind)).unwrap_or((fallback_anchor,fallback_anchor,AnchorKind::Section));
        if state.active.as_ref().is_some_and(|n|
            n.source==source && n.tone==tone && n.message==message && n.at==at && n.owner==owner && n.dismissed_at.is_none()){return;}
        state.active = Some(Notice {
            owner,message, tone, source, at, below, kind, shown_at:None,dismissed_at:None,
        });
    });
    ctx.request_repaint();
}

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum CopyFailure{Missing,NotPrepared,Occupied,Unsupported,Other}

fn write_copy_payload(text:Result<String,String>,
    write:impl FnOnce(String)->Result<(),arboard::Error>)->Result<(),CopyFailure>{
    // A provider can fail before the OS clipboard is even opened. Do not
    // forward details that could contain the message, a path, or a recipient.
    let text=text.map_err(|_|CopyFailure::NotPrepared)?;
    if text.trim().is_empty(){return Err(CopyFailure::Missing);}
    write(text).map_err(|error|match error{
        arboard::Error::ClipboardOccupied=>CopyFailure::Occupied,
        arboard::Error::ClipboardNotSupported=>CopyFailure::Unsupported,
        _=>CopyFailure::Other,
    })
}

fn copy_retry_button(source:&str,label:&str)->&'static str{
    if source=="reception.automatic.copy"{return "‘그대로 복사’ 또는 ‘인사말 포함 복사’를 다시 눌러 주세요.";}
    match label{
        "운송장 번호"=>"‘운송장 복사’를 다시 눌러 주세요.",
        "Excel 저장 경로"|"수신 폴더 경로"=>"‘경로 복사’를 다시 눌러 주세요.",
        "배송 정보"|"기사 연락처"=>"‘복사’를 다시 눌러 주세요.",
        "출고 요청"=>"‘출고 요청 복사’를 다시 눌러 주세요.",
        _=>"복사 버튼을 다시 눌러 주세요.",
    }
}

fn copy_error_message(source:&str,label:&str,failure:CopyFailure)->String{
    let retry=copy_retry_button(source,label);
    match failure{
        CopyFailure::Missing|CopyFailure::NotPrepared=>{
            let guidance=if source=="reception.automatic.copy"{"안내 메시지가 화면에 표시되는지 확인한 뒤"}
                else{"화면에 복사할 내용이 있는지 확인한 뒤"};
            format!("{label} 복사 준비가 끝나지 않았습니다.\n{guidance} {retry}")
        }
        CopyFailure::Occupied=>format!("클립보드가 사용 중이라 {label} 복사에 실패했습니다.\n잠시 후 {retry}"),
        CopyFailure::Unsupported=>format!("현재 환경에서는 클립보드를 사용할 수 없습니다."),
        CopyFailure::Other=>format!("{label} 복사에 실패했습니다.\n{retry}"),
    }
}

/// Explicit copy commands must report the actual OS clipboard write result.
/// The same action anchor and single active notice are reused for repeat clicks.
pub(crate) fn copy_text(ctx:&Context,source:&'static str,label:&str,text:Result<String,String>)->bool{
    copy_text_with_notice(ctx,source,label,text,true)
}

/// Report clipboard failure immediately, but let the operation that records
/// the copy own the single completion notice.
pub(crate) fn copy_text_before_follow_up(ctx:&Context,source:&'static str,label:&str,text:Result<String,String>)->bool{
    copy_text_with_notice(ctx,source,label,text,false)
}

#[cfg(test)]
thread_local!{
    static QA_COPY_OS:std::cell::RefCell<Option<(bool,Vec<String>)>>=const{std::cell::RefCell::new(None)};
}
#[cfg(test)]
pub(crate) fn qa_set_copy_writer(success:bool){
    assert!(std::env::var_os("ASTERISM_SYNTHETIC_COPY_QA_CHILD").is_some());
    QA_COPY_OS.with(|slot|*slot.borrow_mut()=Some((success,Vec::new())));
}
#[cfg(test)]
pub(crate) fn qa_copy_payloads()->Vec<String>{
    QA_COPY_OS.with(|slot|slot.borrow().as_ref().unwrap().1.clone())
}
fn copy_text_with_notice(ctx:&Context,source:&'static str,label:&str,text:Result<String,String>,notify_success:bool)->bool{
    #[cfg(test)]
    if std::env::var_os("ASTERISM_SYNTHETIC_COPY_QA_CHILD").is_some(){
        assert_eq!(source,"reception.automatic.copy","never touch real clipboard in isolated test");
        return copy_text_with_writer(ctx,source,label,text,notify_success,|text|QA_COPY_OS.with(|slot|{
            let mut slot=slot.borrow_mut();let (success,values)=slot.as_mut().expect("synthetic writer configured");
            values.push(text);
            if *success{Ok(())}else{Err(arboard::Error::ClipboardOccupied)}
        }));
    }
    copy_text_with_writer(ctx,source,label,text,notify_success,|text|arboard::Clipboard::new()
        .and_then(|mut clipboard|clipboard.set_text(text)))
}

fn copy_text_with_writer(ctx:&Context,source:&'static str,label:&str,text:Result<String,String>,notify_success:bool,
    write:impl FnOnce(String)->Result<(),arboard::Error>)->bool{
    dispatch_pointer(ctx,source);
    match write_copy_payload(text,write){
        Ok(())=>{
            if notify_success{
                publish(ctx,source,Tone::Success,format!("{label} 복사 완료."));
            }
            true
        }
        Err(failure)=>{
            publish(ctx,source,Tone::Error,copy_error_message(source,label,failure));
            false
        }
    }
}

fn notice_ttl(source:&str,tone:Tone)->Option<Duration>{
    if matches!(source,"clipboard.copy"|"reception.automatic.copy"){
        match tone{
            Tone::Success=>return Some(Duration::from_millis(1500)),
            Tone::Error=>return Some(Duration::from_millis(3000)),
            _=>{}
        }
    }
    match tone{
        Tone::Success=>Some(Duration::from_millis(2500)),
        Tone::Info=>Some(Duration::from_millis(3000)),
        Tone::Validation=>Some(Duration::from_millis(4000)),
        Tone::Error=>None,
    }
}

/// For managers that retain a notice/error String between frames. Emits only
/// once when the *value changes*, and rearms after the owner clears the value.
/// Does not consume an error needed for navigation guards or retry logic.
pub fn sync(
    ctx: &Context, signal: &'static str, source: &'static str,
    tone: Tone, message: Option<&str>,
) {
    let changed = with_state(ctx, |state| {
        match message.filter(|text| !text.trim().is_empty()) {
            Some(value) if state.seen.get(signal).is_some_and(|old| old == value) => false,
            Some(value) => {
                state.seen.insert(signal, value.to_owned());
                true
            }
            None => {
                let cleared = state.seen.remove(signal);
                // Different signals may share one action anchor (e.g. Excel
                // result and error). Clear only the error issued by THIS
                // signal, never a newer failure from a different signal.
                if state.active.as_ref().is_some_and(|n|
                    n.source==source &&
                    matches!(n.tone,Tone::Validation|Tone::Error) &&
                    cleared.as_deref()==Some(n.message.as_str())
                ) {
                    state.active=None;
                }
                false
            }
        }
    });
    if changed {
        if let Some(message) = message {
            publish(ctx, source, tone, message);
        }
    }
}

// All visible bounds come from the same egui galley we actually paint.
// This prevents the CJK/Latin/fallback-font discrepancies of character-count
// estimates and keeps the floating overlay independent of table/card layout.
fn measured_notice(
    ctx: &Context, message: &str, tone: Tone, screen: Rect,
) -> (Vec2, std::sync::Arc<egui::Galley>, f32) {
    let pad_x = f32::from(FLOATING_NOTICE_PADDING_X);
    let pad_y = f32::from(FLOATING_NOTICE_PADDING_Y);
    let close_slot = if tone == Tone::Error {
        theme::SPACE_8 + FLOATING_NOTICE_CLOSE_HIT_SIZE
    } else { 0.0 };
    let chrome = pad_x * 2.0 + FLOATING_NOTICE_ICON_SIZE
        + theme::SPACE_8 + close_slot + theme::FRAME_STROKE_WIDTH * 2.0;
    let max_width = MAX_WIDTH.min((screen.width() - SCREEN_MARGIN * 2.0).max(1.0));
    let wrap_width = (max_width - chrome).max(1.0);
    let galley = ctx.fonts_mut(|fonts| fonts.layout(
        message.to_owned(),
        typography::floating_notice_font(),
        theme::text_ink(theme::TextRole::Value,theme::TextState::Normal),
        wrap_width,
    ));
    let width = (galley.size().x + chrome).min(max_width);
    let content_height = galley.size().y.max(FLOATING_NOTICE_ICON_SIZE)
        .max(if tone == Tone::Error {
            FLOATING_NOTICE_CLOSE_HIT_SIZE
        } else { 0.0 });
    let desired_height = content_height + pad_y * 2.0
        + theme::FRAME_STROKE_WIDTH * 2.0;
    let max_height = (screen.height() - SCREEN_MARGIN * 2.0
        - FLOATING_NOTICE_POINTER_HEIGHT).max(1.0);
    (Vec2::new(width, desired_height.max(MIN_HEIGHT).min(max_height)), galley, content_height)
}

#[cfg(test)]
fn placement(anchor:Pos2,size:Vec2,screen:Rect,kind:AnchorKind)->(Pos2,bool){
    placement_element(anchor,anchor,size,screen,kind)
}
fn placement_element(anchor:Pos2,below:Pos2,size:Vec2,screen:Rect,_kind:AnchorKind)->(Pos2,bool){
    let min_x = screen.left() + SCREEN_MARGIN;
    let max_x = (screen.right() - SCREEN_MARGIN - size.x).max(min_x);
    // Center above or below the manipulated element, never its click point.
    let offset_x=size.x/2.0;
    let x = (anchor.x - offset_x).clamp(min_x, max_x);

    let above_y = anchor.y - ANCHOR_GAP - size.y;
    let below_y = below.y + ANCHOR_GAP;
    let room_above = anchor.y - screen.top() - SCREEN_MARGIN;
    let room_below = screen.bottom() - SCREEN_MARGIN - below.y;
    let above = above_y >= screen.top() + SCREEN_MARGIN
        || (below_y + size.y > screen.bottom() - SCREEN_MARGIN
            && room_above >= room_below);
    let min_y = screen.top() + SCREEN_MARGIN;
    let max_y = (screen.bottom() - SCREEN_MARGIN - size.y).max(min_y);
    let y = (if above { above_y } else { below_y }).clamp(min_y,max_y);
    (Pos2::new(x,y),above)
}

// Fixed vector glyphs: never use font-dependent ?/!/i characters.
// Align to the first text row, not the middle of a multi-line explanation.
fn paint_status_icon(painter: &egui::Painter, center: Pos2, tone: Tone) {
    let ink = match tone {
        Tone::Success => theme::message_ink(theme::MessageInkRole::Success),
        Tone::Info => theme::icon_ink(theme::IconRole::Secondary,theme::VisualState::Normal),
        Tone::Validation | Tone::Error => theme::message_ink(theme::MessageInkRole::Danger),
    };
    let scale=FLOATING_NOTICE_ICON_SIZE/16.0;
    let at=|x,y|center+Vec2::new(x,y)*scale;
    let stroke = Stroke::new(1.5*scale, ink);
    painter.circle_stroke(center,6.5*scale,stroke);
    match tone {
        Tone::Success => {
            painter.line_segment([
                at(-3.1,0.0),
                at(-0.7,2.4),
            ],stroke);
            painter.line_segment([
                at(-0.7,2.4),
                at(3.5,-2.7),
            ],stroke);
        }
        Tone::Info => {
            painter.circle_filled(at(0.0,-2.6),0.9*scale,ink);
            painter.line_segment([
                at(0.0,0.1),
                at(0.0,3.6),
            ],stroke);
        }
        Tone::Validation | Tone::Error => {
            painter.line_segment([
                at(0.0,-3.4),
                at(0.0,1.0),
            ],stroke);
            painter.circle_filled(at(0.0,3.7),0.9*scale,ink);
        }
    }
}

// The arrow belongs to the body's 1pt outline, not a second bordered box.
// Paint a filled triangle, cover ONLY the body border underneath its base,
// then trace the two exposed sides. No doubled base stroke or white seam.
fn paint_tail(
    painter: &egui::Painter, rect: Rect, anchor: Pos2, above: bool,
) {
    let half = FLOATING_NOTICE_POINTER_HALF_WIDTH;
    let height = FLOATING_NOTICE_POINTER_HEIGHT;
    let radius = f32::from(theme::CONTROL_RADIUS);
    let inset=radius+half+2.0;
    if rect.width()<inset*2.0{return;}
    let tail_x = anchor.x.clamp(rect.left()+inset,rect.right()-inset);
    let base_y = if above { rect.bottom() - 0.5 } else { rect.top() + 0.5 };
    let tip_y = if above { rect.bottom() + height } else { rect.top() - height };
    // If the screen forced the box to overlap its source, omit the pointer
    // rather than point a triangle at unrelated content.
    if (above && rect.bottom() > anchor.y - height)
        || (!above && rect.top() < anchor.y + height)
    {
        return;
    }
    let left = Pos2::new(tail_x-half,base_y);
    let right = Pos2::new(tail_x+half,base_y);
    let tip = Pos2::new(tail_x,tip_y);
    let palette=theme::surface_palette(theme::SurfaceRole::Notice,theme::VisualState::Normal);
    painter.add(egui::Shape::convex_polygon(
        vec![left,right,tip], palette.fill, Stroke::NONE,
    ));
    painter.line_segment([left,right],Stroke::new(
        theme::FRAME_STROKE_WIDTH + 1.5,palette.fill,
    ));
    let stroke = Stroke::new(theme::FRAME_STROKE_WIDTH, palette.border);
    painter.line_segment([left,tip],stroke);
    painter.line_segment([tip,right],stroke);
}

fn paint_close(painter: &egui::Painter, center: Pos2) {
    let ink = Stroke::new(1.4_f32,theme::icon_ink(theme::IconRole::Secondary,theme::VisualState::Normal));
    painter.line_segment([
        center + Vec2::new(-3.2,-3.2),
        center + Vec2::new(3.2,3.2),
    ],ink);
    painter.line_segment([
        center + Vec2::new(-3.2,3.2),
        center + Vec2::new(3.2,-3.2),
    ],ink);
}

/// A notice lives for its existing readable duration after the entrance.
struct NoticeFrame {
    alpha: f32,
    scale: f32,
    can_interact: bool,
    repaint_after: Option<Duration>,
}

fn notice_frame(now:f64,start:f64,hold:Option<Duration>,dismissed_at:Option<f64>,
    effects:EffectLevel)->Option<NoticeFrame>{
    let entrance=if effects==EffectLevel::Off{0.0}else{APPEAR_SECONDS};
    let exit=if effects==EffectLevel::Off{0.0}else{FADE_OUT_SECONDS};
    let exit_start=dismissed_at.or_else(||hold.map(|hold|start+entrance+hold.as_secs_f64()));
    if let Some(at)=exit_start{
        if now>=at{
            let t=ui_effects::progress(now,at,exit);
            return (t<1.0).then_some(NoticeFrame{
                alpha:(1.0-t).powi(2),scale:1.0,can_interact:false,repaint_after:Some(Duration::ZERO)
            });
        }
    }
    let t=ui_effects::progress(now,start,entrance);
    let eased=ui_effects::ease_out_cubic(t);
    let scale=if effects==EffectLevel::Normal{0.5+0.5*eased}else{1.0};
    Some(NoticeFrame{alpha:eased,scale,can_interact:t>=1.0,
        repaint_after:if t<1.0{Some(Duration::ZERO)}
            else{exit_start.map(|at|Duration::from_secs_f64((at-now).max(0.0)))}})
}

/// Top-layer overlay, measured by the same font/layout used for painting.
/// The popup reserves no size in the underlying fixed/virtualized tables.
pub fn show(ctx: &Context) {
    let now=ctx.input(|input|input.time);
    let effects=ui_effects::level(ctx);
    let Some(owner)=with_state(ctx,|s|s.active.as_ref().map(|n|n.owner)) else{return;};
    let visible=crate::overlay::notice_visible(ctx,owner);
    let state=with_state(ctx,|s|{
        let n=s.active.as_mut()?;
        let started=if visible{*n.shown_at.get_or_insert(now)}else{n.shown_at?};
        let frame=notice_frame(now,started,notice_ttl(n.source,n.tone),n.dismissed_at,effects);
        if let Some(frame)=frame{Some((n.clone(),frame))}
        else{s.active=None;None}
    });
    let Some((active,frame))=state else{return;};
    if !visible{return;}
    if let Some(delay)=frame.repaint_after{ctx.request_repaint_after(delay);}

    // Preserve original notice identity for sync/clear and deduplication.
    let display=if matches!(active.tone,Tone::Error|Tone::Validation){
        crate::user_error::display(active.source,&active.message)
    }else{std::borrow::Cow::Borrowed(active.message.as_str())};
    let screen = ctx.content_rect();
    let (size, galley, _content_height) = measured_notice(
        ctx, display.as_ref(), active.tone, screen,
    );
    let (at,above)=placement_element(active.at,active.below,size,screen,active.kind);
    let pad_x = f32::from(FLOATING_NOTICE_PADDING_X);
    let pad_y = f32::from(FLOATING_NOTICE_PADDING_Y);
    let mut close = false;
    let drawn=crate::overlay::area(Id::new(NOTICE_ID).with("bubble"),crate::overlay::AreaRole::Notice)
        .fixed_pos(at)
        .movable(false)
        .fade_in(false)
        .interactable(frame.can_interact && (active.tone==Tone::Error || galley.size().y > size.y-2.0*pad_y))
        .show(ctx, |ui| {
            ui.multiply_opacity(frame.alpha);
            let (rect, _) = ui.shared_allocate_exact_size(size,Sense::hover());
            #[cfg(test)]
            crate::ui_test_support::record_component_geometry("notice",rect,ui.clip_rect(),None);
            let painter = ui.painter().clone();
            // Soft 3pt/down shadow separates overlapping fields from their
            // floating result, without changing the approved grey palette.
            painter.add(egui::epaint::Shadow{
                offset:FLOATING_NOTICE_SHADOW_OFFSET,
                blur:FLOATING_NOTICE_SHADOW_BLUR,
                spread:0,
                color:theme::shadow_ink(
                    FLOATING_NOTICE_SHADOW_ALPHA
                ),
            }.as_shape(rect,theme::CONTROL_RADIUS));
            let palette=theme::surface_palette(theme::SurfaceRole::Notice,theme::VisualState::Normal);
            theme::paint_bordered_surface(&painter,rect,theme::CONTROL_RADIUS,palette.fill,palette.border);
            paint_tail(&painter,rect,if above{active.at}else{active.below},above);
            // All rows use the same notice font; average laid-out row height
            // is stable even when egui has wrapped a long message.
            let first_row_height = galley.size().y /
                galley.rows.len().max(1) as f32;
            let first_center = rect.top() + pad_y + first_row_height.max(FLOATING_NOTICE_ICON_SIZE)/2.0;
            paint_status_icon(&painter,Pos2::new(
                rect.left()+pad_x + FLOATING_NOTICE_ICON_SIZE/2.0,
                first_center
            ),active.tone);
            let text_left = rect.left() + pad_x
                + FLOATING_NOTICE_ICON_SIZE + theme::SPACE_8;
            let text_top = rect.top() + pad_y;
            let close_slot = if active.tone==Tone::Error {
                FLOATING_NOTICE_CLOSE_HIT_SIZE + theme::SPACE_8
            } else { 0.0 };
            let text_right = rect.right() - pad_x - close_slot;
            let text_visible_height = (rect.bottom() - pad_y - text_top)
                .max(1.0);
            let text_rect = Rect::from_min_size(
                Pos2::new(text_left,text_top),
                Vec2::new((text_right - text_left).max(1.0),text_visible_height),
            );
            if galley.size().y <= text_visible_height {
                painter.galley(text_rect.min,galley.clone(),theme::text_ink(theme::TextRole::Value,theme::TextState::Normal));
            } else {
                // Only exceptionally long failure details scroll INSIDE the
                // floating box. Never increase the underlying page height.
                ui.scope_builder(
                    egui::UiBuilder::new()
                        .id_salt("floating-notice-detail-scroll")
                        .aligned_max_rect(text_rect),
                    |inner| {
                        inner.restrict_shared_clip(text_rect);
                        inner.apply_shared_width(crate::ui_layout::geometry::CardWidthPolicy::Fixed,text_rect.width());
                        crate::scrollbar::scroll_area(crate::scrollbar::ScrollAxes::Vertical)
                            .id_salt("floating-notice-scroll")
                            .auto_shrink([false,false])
                            .max_height(text_rect.height())
                            .show(inner,|content| {
                                content.apply_shared_width(crate::ui_layout::geometry::CardWidthPolicy::Fixed,text_rect.width().max(1.0));
                                content.add(egui::Label::new(
                                    typography::floating_notice_text(display.as_ref())
                                ).wrap());
                            });
                    },
                );
            }
            if active.tone == Tone::Error {
                let side=FLOATING_NOTICE_CLOSE_HIT_SIZE;
                let center=Pos2::new(
                    rect.right()-pad_x-side/2.0,
                    rect.top()+pad_y+side/2.0,
                );
                let hit=Rect::from_center_size(center,Vec2::splat(side));
                let response=ui.interact(
                    hit,Id::new(NOTICE_ID).with("close"),Sense::click()
                );
                #[cfg(test)]
                crate::ui_test_support::record_highlight_target("notice close",response.rect,ui.clip_rect());
                #[cfg(test)]
                crate::ui_test_support::record_control_response("notice close",&response,ui.clip_rect(),None);
                remember_response(ui.ctx(),&response);
                crate::highlight::action_hover(ui,&response,crate::highlight::Geometry::Compact,false);
                paint_close(&painter,center);
                close=frame.can_interact && response.clicked();
            }
            rect
        });
    if frame.scale<1.0{
        let rect=drawn.inner;
        let pivot=if above{rect.center_bottom()}else{rect.center_top()};
        let max_lift=if above{
            (screen.bottom()-rect.bottom()-FLOATING_NOTICE_POINTER_HEIGHT).max(0.0)
        }else{(screen.bottom()-rect.bottom()).max(0.0)};
        let lift=(2.0*(1.0-frame.scale)*APPEAR_LIFT).min(max_lift);
        let translation=pivot.to_vec2()*(1.0-frame.scale)+Vec2::new(0.0,lift);
        // Transform only the notice paint, not the base layout or its hitboxes.
        ctx.transform_layer_shapes(drawn.response.layer_id,
            egui::emath::TSTransform::new(translation,frame.scale));
    }
    if close{
        with_state(ctx,|state|{
            if effects==EffectLevel::Off{state.active=None;}
            else if let Some(n)=state.active.as_mut(){n.dismissed_at=Some(now);}
        });
        ctx.request_repaint();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn workflow_copy_defers_success_but_not_clipboard_failure(){
        let source="reception.automatic.copy";
        let label="계좌 안내 메시지";
        let ctx=Context::default();
        assert!(copy_text_with_writer(&ctx,source,label,Ok("안내 문구".into()),false,|text|{
            assert_eq!(text,"안내 문구");
            Ok(())
        }));
        assert!(!with_state(&ctx,|s|s.active.is_some()),"no early toast while copy history is saving");
        assert!(!copy_text_with_writer(&ctx,source,label,Ok("안내 문구".into()),false,|_|
            Err(arboard::Error::ClipboardOccupied)));
        assert!(with_state(&ctx,|s|s.active.as_ref().is_some_and(|n|n.tone==Tone::Error)));
        let ordinary=Context::default();
        assert!(copy_text_with_writer(&ordinary,source,label,Ok("안내 문구".into()),true,|_|Ok(())));
        assert!(with_state(&ordinary,|s|s.active.as_ref().is_some_and(|n|n.tone==Tone::Success)));
    }

    #[test]
    fn failed_copy_does_not_echo_details_and_points_at_the_matching_button(){
        let invalid=write_copy_payload(Err("개인 파일: C:\\Users\\private\\note.txt".into()),|_|panic!("must not touch clipboard"));
        assert_eq!(invalid,Err(CopyFailure::NotPrepared));
        let message=copy_error_message("reception.automatic.copy","계좌 안내 메시지",invalid.unwrap_err());
        assert!(message.contains("‘그대로 복사’"));
        assert!(message.contains("‘인사말 포함 복사’"));
        assert!(!message.contains("private"));
        assert_eq!(write_copy_payload(Ok(" ".into()),|_|panic!("must not touch clipboard")),Err(CopyFailure::Missing));
        let occupied=write_copy_payload(Ok("0123".into()),|text|{
            assert_eq!(text,"0123");Err(arboard::Error::ClipboardOccupied)
        }).unwrap_err();
        assert!(copy_error_message("clipboard.copy","운송장 번호",occupied).contains("‘운송장 복사’"));
        assert!(copy_error_message("clipboard.copy","Excel 저장 경로",CopyFailure::Other).contains("‘경로 복사’"));
    }

    #[test]
    fn notice_motion_grows_only_on_entry_and_fades_at_full_size(){
        let start=2.0;
        let hold=Some(Duration::from_secs(3));
        let sample=|t|notice_frame(t,start,hold,None,EffectLevel::Normal);
        let first=sample(start).unwrap();
        assert_eq!((first.alpha,first.scale,first.can_interact),(0.0,0.5,false));
        let growing=sample(2.25).unwrap();
        assert!(growing.scale>0.5&&growing.scale<1.0);
        assert!(growing.alpha>0.0&&growing.alpha<1.0);
        let settled=sample(2.5).unwrap();
        assert_eq!((settled.alpha,settled.scale,settled.can_interact),(1.0,1.0,true));
        assert_eq!(settled.repaint_after,Some(Duration::from_secs(3)));
        let leaving=sample(5.625).unwrap();
        assert_eq!(leaving.scale,1.0);
        assert!(leaving.alpha>0.0&&leaving.alpha<1.0&&!leaving.can_interact);
        assert!(sample(5.75).is_none());
    }

    #[test]
    fn persistent_error_keeps_its_lifetime_and_motion_preferences_apply(){
        let sample=|now,dismissed,effects|notice_frame(now,1.0,None,dismissed,effects);
        let resting=sample(70.0,None,EffectLevel::Normal).unwrap();
        assert!(resting.can_interact&&resting.repaint_after.is_none());
        assert!(sample(70.125,Some(70.0),EffectLevel::Normal).unwrap().alpha<1.0);
        assert!(sample(70.25,Some(70.0),EffectLevel::Normal).is_none());
        let simple=sample(1.2,None,EffectLevel::Simple).unwrap();
        assert_eq!(simple.scale,1.0);
        assert!(simple.alpha<1.0);
        let off=sample(1.0,None,EffectLevel::Off).unwrap();
        assert_eq!((off.alpha,off.scale,off.can_interact),(1.0,1.0,true));
        assert!(sample(70.0,Some(70.0),EffectLevel::Off).is_none());
    }

    #[test]
    fn explicit_origin_survives_section_repaint_and_later_action(){
        let ctx=Context::default();
        begin_page(&ctx,"Reception");
        let first=Pos2::new(300.0,220.0);
        record(&ctx,"test.action",first,AnchorKind::Action);
        section(&ctx,"test.action",Rect::from_center_size(Pos2::new(30.0,50.0),Vec2::splat(20.0)));
        publish(&ctx,"test.action",Tone::Success,"saved");
        assert_eq!(with_state(&ctx,|s|s.active.as_ref().unwrap().at),first);
        let origin=capture_origin(&ctx,"test.action").unwrap();
        record(&ctx,"test.action",Pos2::new(600.0,400.0),AnchorKind::Action);
        publish_from(&ctx,"test.action",Tone::Success,"first saved",Some(&origin));
        assert_eq!(with_state(&ctx,|s|s.active.as_ref().unwrap().at),first);
        begin_page(&ctx,"History");
        begin_page(&ctx,"Reception");
        publish_from(&ctx,"test.action",Tone::Success,"old saved",Some(&origin));
        assert!(with_state(&ctx,|s|s.active.is_none()));
    }
    #[test]
    fn dropdown_selection_feedback_is_anchored_to_trigger_not_menu_row(){
        let ctx=Context::default();
        begin_page(&ctx,"Freight");
        let trigger=Rect::from_min_size(
            Pos2::new(440.0,120.0),Vec2::new(160.0,34.0)
        );
        dropdown_popup_trigger(&ctx,trigger);
        dropdown_option_selected(&ctx);
        dispatch_pointer(&ctx,"freight.action");
        publish(&ctx,"freight.action",Tone::Success,"배송 그룹 변경 완료");
        let notice=with_state(&ctx,|state|state.active.clone()).unwrap();
        assert_eq!(notice.at,trigger.center_top());
        assert_eq!(notice.kind,AnchorKind::Action);
    }

    #[test]
    fn uncommitted_dropdown_selection_never_reanchors_a_later_action(){
        let ctx=Context::default();
        begin_page(&ctx,"Freight");
        dropdown_popup_trigger(&ctx,Rect::from_min_size(
            Pos2::new(440.0,120.0),Vec2::new(160.0,34.0)
        ));
        dropdown_option_selected(&ctx);
        begin_page(&ctx,"Freight");
        assert!(with_state(&ctx,|state|state.dropdown_selected_trigger.is_none()));
        assert!(crate::overlay::popup_trigger_origin(&ctx).is_none());
    }

    #[test]
    fn element_anchor_ignores_mouse_and_uses_bottom_edge_when_flipped(){
        let ctx=Context::default();
        begin_page(&ctx,"Reception");
        let rect=Rect::from_min_size(Pos2::new(120.0,10.0),Vec2::new(100.0,36.0));
        remember_element(&ctx,rect);
        dispatch_pointer(&ctx,"test.action");
        publish(&ctx,"test.action",Tone::Validation,"input");
        let n=with_state(&ctx,|s|s.active.clone()).unwrap();
        assert_eq!(n.at,rect.center_top());
        assert_eq!(n.below,rect.center_bottom());
        let screen=Rect::from_min_size(Pos2::ZERO,Vec2::new(500.0,350.0));
        let (pos,above)=placement_element(n.at,n.below,Vec2::new(160.0,40.0),screen,n.kind);
        assert!(!above);
        assert!(pos.y>=rect.bottom()+ANCHOR_GAP);
        assert_eq!(pos.x+80.0,rect.center().x);
    }
    #[test]
    fn notice_flips_when_there_is_no_room_above() {
        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(500.0, 350.0));
        let (pos, above) = placement(Pos2::new(320.0, 12.0), Vec2::new(200.0, 40.0), screen, AnchorKind::Action);
        assert!(!above);
        assert!(pos.y > 12.0);
        assert!(pos.x + 200.0 <= screen.right() - SCREEN_MARGIN + 0.01);
    }
    #[test]
    fn notice_prefers_caret_above() {
        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(500.0, 350.0));
        let (pos, above) = placement(Pos2::new(100.0, 200.0), Vec2::new(180.0, 40.0), screen, AnchorKind::Caret);
        assert!(above);
        assert!(pos.y + 40.0 < 200.0);
    }
    #[test]
    fn measured_korean_and_latin_message_wraps_without_exceeding_maximum() {
        let ctx=Context::default();
        let screen=Rect::from_min_size(Pos2::ZERO,Vec2::new(900.0,620.0));
        let mut outcome=None;
        let _=ctx.run(egui::RawInput::default(),|ctx|{
            let message="상품 가격이 저장되지 않았습니다. 거래처 기준과 기존 상품 분류를 확인한 후 다시 시도하세요. ".repeat(6)
                + "detail: RECONCILIATION_CONFLICT";
            let (size,galley,_) = measured_notice(ctx,&message,Tone::Error,screen);
            outcome=Some((size,galley.rows.len()));
        });
        let (size,rows)=outcome.expect("measured inside the font pass");
        assert!(size.x<=MAX_WIDTH +0.01);
        assert!(size.y<=screen.height() - 2.0*SCREEN_MARGIN);
        assert!(rows>1,"long notice must wrap based on actual glyph widths");
    }
    #[test]
    fn narrow_viewport_keeps_notice_rect_inside_screen() {
        let screen=Rect::from_min_size(Pos2::ZERO,Vec2::new(240.0,190.0));
        let (pos,_)=placement(
            Pos2::new(238.0,185.0),Vec2::new(220.0,70.0),screen,
            AnchorKind::Section
        );
        assert!(pos.x>=screen.left()+SCREEN_MARGIN);
        assert!(pos.y>=screen.top()+SCREEN_MARGIN);
        assert!(pos.x +220.0<=screen.right()-SCREEN_MARGIN+0.01);
        assert!(pos.y +70.0<=screen.bottom()-SCREEN_MARGIN+0.01);
    }
    #[test]
    fn clearing_success_signal_does_not_hide_a_new_save_failure() {
        let ctx = Context::default();
        begin_page(&ctx,"Excel");
        sync(&ctx,"excel.result","excel.action",Tone::Success,Some("저장했습니다."));
        sync(&ctx,"excel.error","excel.action",Tone::Error,Some("저장에 실패했습니다."));
        sync(&ctx,"excel.result","excel.action",Tone::Success,None);
        let active=with_state(&ctx,|state|state.active.clone()).expect("error persists");
        assert_eq!(active.tone,Tone::Error);
        assert_eq!(active.message,"저장에 실패했습니다.");
        sync(&ctx,"excel.error","excel.action",Tone::Error,None);
        assert!(with_state(&ctx,|state|state.active.is_none()));
    }
    #[test]
    fn page_revisit_does_not_replay_old_success() {
        let ctx = Context::default();
        begin_page(&ctx,"Products");
        sync(&ctx,"product.result","products.action",Tone::Success,Some("가격 저장 완료"));
        begin_page(&ctx,"History");
        begin_page(&ctx,"Products");
        sync(&ctx,"product.result","products.action",Tone::Success,Some("가격 저장 완료"));
        assert!(with_state(&ctx,|state|state.active.is_none()));
    }
}


#[cfg(test)]
mod shared_floating_notice_rendered_geometry_tests{
    use super::*;
    use crate::ui_test_support::{test_context,painted_text_rects,assert_rect_geometry,
        assert_rect_inside,assert_geometry_value};

    #[test]
    fn rendered_notice_uses_the_same_motion_for_body_and_text(){
        let ctx=test_context();
        let screen=Rect::from_min_size(Pos2::ZERO,Vec2::new(600.0,450.0));
        let label="Notice motion probe";
        let ink=theme::surface_palette(theme::SurfaceRole::Notice,theme::VisualState::Normal).fill;
        let render=|t|ctx.run(egui::RawInput{screen_rect:Some(screen),time:Some(t),..Default::default()},|ctx|{
            begin_page(ctx,"motion");
            if t==1.0{
                record(ctx,"motion",Pos2::new(300.0,250.0),AnchorKind::Section);
                publish(ctx,"motion",Tone::Info,label);
            }
            show(ctx);
        });
        let read=|out:&egui::FullOutput|{
            let text=painted_text_rects(out,label).into_iter().next().unwrap().0;
            out.shapes.iter().filter_map(|entry|match &entry.shape{
                egui::Shape::Rect(r) if r.rect.contains(text.center()) && r.rect.height()>=MIN_HEIGHT/2.0
                    && r.fill.a()>0 => Some((r.rect,r.fill.a(),text)),
                _=>None
            }).max_by_key(|(_,alpha,_)|*alpha).expect("painted notice body")
        };
        let _=render(1.0);
        let (grow,grow_alpha,grow_text)=read(&render(1.15));
        let (rest,rest_alpha,rest_text)=read(&render(1.5));
        let (fade,fade_alpha,fade_text)=read(&render(4.625));
        assert!(grow.width()<rest.width()&&grow_text.width()<rest_text.width());
        assert!(grow_alpha<rest_alpha&&fade_alpha<rest_alpha);
        assert_eq!(rest_alpha,ink.a());
        assert_rect_geometry("stationary fade body",rest,fade,0.1);
        assert_rect_geometry("stationary fade text",rest_text,fade_text,0.1);
        assert!(painted_text_rects(&render(4.75),label).is_empty());
    }

    #[test]
    fn actual_notice_paint_stays_within_screen_without_moving_underlying_controls(){
        for width in [480.0,800.0]{
            let ctx=test_context();
            let screen=Rect::from_min_size(Pos2::ZERO,Vec2::new(width,500.0));
            let mut baseline=None;
            for message in [None,Some("저장 완료"),Some("배송 정보 확인이 필요합니다. 변경된 정보를 확인해 주세요."),None]{
                let mut geometry=None;
                let mut last=None;
                // Allow the notice to finish its entrance before measuring.
                for _ in 0..12{
                    let time=ctx.input(|input|input.time)+0.1;
                    last=Some(ctx.run(egui::RawInput{screen_rect:Some(screen),time:Some(time),
                        predicted_dt:0.1,..Default::default()},|ctx|{
                        egui::CentralPanel::default().show(ctx,|ui|{
                            let action=crate::button::action(ui,"검증",theme::ButtonRole::Standard,true);
                            let next=ui.shared_allocate_exact_size(Vec2::new(80.0,20.0),Sense::hover()).0;
                            geometry=Some((action.rect,next));
                            if let Some(text)=message{
                                if with_state(ctx,|s|s.active.as_ref().is_none_or(|n|n.message!=text)){
                                    action_rect(ctx,"geometry.notice",action.rect);
                                    publish(ctx,"geometry.notice",Tone::Info,text);
                                }
                            }else{
                                with_state(ctx,|s|s.active=None);
                            }
                        });
                        show(ctx);
                    }));
                }
                let (action,next)=geometry.expect("underlying controls");
                if let Some((old,old_next))=baseline{
                    assert_rect_geometry("notice anchor",action,old,0.5);
                    assert_rect_geometry("notice following control",next,old_next,0.5);
                }else{baseline=Some((action,next));}
                let output=last.expect("notice paint");
                if let Some(text)=message{
                    let (ink,clip)=painted_text_rects(&output,text).into_iter().next().expect("notice caption paint");
                    let mut bubbles=Vec::new();
                    fn collect(shape:&egui::Shape,out:&mut Vec<Rect>){
                        match shape{
                            egui::Shape::Rect(r) if r.fill==theme::surface_palette(theme::SurfaceRole::Notice,theme::VisualState::Normal).fill=>out.push(r.rect),
                            egui::Shape::Vec(shapes)=>for shape in shapes{collect(shape,out);},
                            _=>{}
                        }
                    }
                    for shape in &output.shapes{collect(&shape.shape,&mut bubbles);}
                    let bubble=bubbles.into_iter().find(|r|r.contains(ink.center()))
                        .expect("painted notice background");
                    assert_rect_inside("notice bubble",bubble,screen.shrink(SCREEN_MARGIN),1.0);
                    assert_rect_inside("notice caption",ink,bubble,1.0);
                    assert_rect_inside("notice caption clip",ink,clip,1.0);
                    assert!(bubble.width()<=MAX_WIDTH+1.0);
                    let active=with_state(&ctx,|s|s.active.clone()).expect("active notice");
                    let (size,_,_)=measured_notice(&ctx,text,Tone::Info,screen);
                    let (pos,_)=placement_element(active.at,active.below,size,screen,active.kind);
                    assert_geometry_value("notice","anchor x",bubble.left(),pos.x,1.0);
                    assert_geometry_value("notice","anchor y",bubble.top(),pos.y,1.0);
                }else{
                    assert!(painted_text_rects(&output,"저장 완료").is_empty());
                }
            }
        }
    }
}
