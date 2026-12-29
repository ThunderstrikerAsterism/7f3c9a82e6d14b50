//! Shared native input construction, formatting and exact-cell editing.
use crate::ui_layout::geometry::{SharedPainterClipExt as _,SharedUiClipExt as _};
use crate::ui_layout::geometry::SharedAllocationExt as _;
use crate::ui_layout::geometry::AlignedUiBuilderExt as _;
use crate::ui_layout::geometry::UiWidthPolicyExt as _;
use eframe::egui::{self,Align,Layout,Rect,Response,Stroke,Ui,Vec2};
use crate::{theme,typography};
use crate::button::{date_navigation_segment_button,DateNavigationSegmentGlyph};
use crate::ui_primitives::{navigation_segment_child,date_navigation_segmented_surface_with_state};
#[cfg(test)]
use crate::ui_test_support::test_context;

/// Placeholder ink is independent of the actual input value and general UI text.
const INPUT_PLACEHOLDER_COLOR:egui::Color32=
    theme::text_ink(theme::TextRole::Value,theme::TextState::Placeholder);

fn input_placeholder(text:&str)->egui::RichText{
    typography::input_placeholder_ink(text,INPUT_PLACEHOLDER_COLOR)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum FieldKind {
    #[cfg(test)]
    Text,
    #[cfg(test)]
    Telephone,
    #[cfg(test)]
    Quantity,
    Money,
    #[cfg(test)]
    Address,
}

impl FieldKind {
    pub(crate) fn preferred_width(self) -> f32 {
        match self {
            #[cfg(test)]
            Self::Text => 180.0,
            #[cfg(test)]
            Self::Telephone => 142.0,
            #[cfg(test)]
            Self::Quantity => 68.0,
            Self::Money => 112.0,
            #[cfg(test)]
            Self::Address => 320.0,
        }
    }
}

/// Shared construction for single-line text and numeric editors. Wrappers
/// retain their semantic font, allocation, focus and business behavior.
pub(crate) fn singleline_editor<'a>(
    value:&'a mut dyn egui::TextBuffer,font:impl Into<egui::FontSelection>,width:f32,
    align:Align,margin:egui::Margin
)->egui::TextEdit<'a>{
    #[cfg_attr(clippy,expect(clippy::disallowed_methods,reason="shared single-line input constructor"))]
    let editor=egui::TextEdit::singleline(value).font(font)
        .horizontal_align(align).vertical_align(Align::Center)
        .margin(margin).desired_width(width);
    editor
}

/// Shared form TextEdit; its baseline stays constant as text is entered.
pub(crate) fn form_singleline_editor<'a>(
    ui:&Ui,value:&'a mut dyn egui::TextBuffer,font:egui::FontId,width:f32,align:Align
)->egui::TextEdit<'a>{
    let margin=typography::form_input_margin_for_font(ui,font.clone(),typography::form_input_text_margin());
    singleline_editor(value,font,width,align,margin)
}

/// Allocate a native single-line input in the current layout. A permission
/// scope is opt-in: direct/read-only slots must not gain a child UI ID or
/// a different cursor advance merely by sharing the allocator.
pub(crate) fn allocate_singleline_field(
    ui:&mut Ui,size:Vec2,edit:egui::TextEdit<'_>,enabled:Option<bool>
)->Response{
    // add_sized alone supplies available space, not a native minimum during
    // content-fitted window sizing passes. Reserve the requested height in
    // the TextEdit itself, including its margins, without changing width policy.
    let edit=edit.min_size(Vec2::new(0.0,size.y));
    let place=|slot:&mut Ui|crate::highlight_native::fixed_text_edit_geometry(
        slot,|slot|slot.shared_add_sized(size,edit));
    let response=match enabled{
        Some(enabled)=>ui.add_enabled_ui(enabled,place).inner,
        None=>place(ui),
    };
    #[cfg(test)]
    crate::ui_test_support::record_control_response("input",&response,ui.clip_rect(),Some(size.y));
    response
}

/// Standard form width policy; compact rate fields retain their 1pt floor.
fn form_field_width(ui:&Ui,preferred:f32)->f32{
    preferred.min(ui.available_width().max(60.0))
}

/// Short body-text input (for rates and percentages): same caret, selection,
/// margins and row height as every form editor. Font remains proportional,
/// so the independent Consolas +2.5pt data-value tweak is not involved.
pub(crate) fn compact_text_field(
    ui:&mut Ui,value:&mut String,width:f32,enabled:bool
)->Response{
    let width=width.min(ui.available_width().max(1.0)).max(1.0);
    let edit=form_singleline_editor(ui,value,typography::input_control_font(),width,Align::LEFT);
    allocate_singleline_field(ui,Vec2::new(width,theme::INPUT_HEIGHT),edit,Some(enabled))
}


/** Format domestic phone drafts without discarding unsupported input.
 * Preserve incomplete numbers, and do not reinterpret international numbers,
 * extensions or multiple contacts as a single domestic number. */
pub(crate) fn contact_pair_missing(phone:&str,mobile:&str)->bool{
    phone.trim().is_empty()&&mobile.trim().is_empty()
}

pub(crate) fn formatted_phone_input(raw:&str)->Option<String>{
    if !raw.chars().all(|c|c.is_ascii_digit()||matches!(c,'-'|'('|')'|'.'|'（'|'）'|'‐'|'‑'|'–'|'−')||c.is_whitespace()){
        return None;
    }
    let digits:String=raw.chars().filter(char::is_ascii_digit).collect();
    if digits.is_empty(){return Some(digits);}
    let len=digits.len();
    let (prefix,middle,max_len)=if digits.starts_with("02"){
        (2,if len>=10{4}else{3},10)
    }else if digits.starts_with("010"){
        (3,4,11)
    }else if digits.starts_with("050")||digits.starts_with("0303"){
        (4,if len>=12{4}else{3},12)
    }else if ["011","016","017","018","019","031","032","033","041","042","043","044",
        "051","052","053","054","055","061","062","063","064","060","070","080"].iter().any(|p|digits.starts_with(*p)){
        (3,if len>=11{4}else{3},11)
    }else if ["15","16","18"].iter().any(|p|digits.starts_with(*p)){
        (4,4,8)
    }else{
        // A partial or unknown prefix must remain editable without losing digits.
        return Some(digits).filter(|_|len<=2);
    };
    if len>max_len{return None;}
    let mut formatted=String::with_capacity(len+2);
    for (i,c) in digits.chars().enumerate(){
        if i==prefix || (i==prefix+middle && max_len!=8){formatted.push('-');}
        formatted.push(c);
    }
    Some(formatted)
}

/// If native TextEdit removed only an automatic separator, remove the
/// adjacent digit instead. Ordinary selection replacement/paste is untouched.
fn phone_separator_delete(before:&str,raw:&str,index:usize,backspace:bool)->Option<(String,usize)>{
    if formatted_phone_input(before).as_deref()!=Some(before){return None;}
    automatic_hyphen_delete(before,raw,index,backspace)
}

/// Caller has established that the previous separators were automatic.
pub(crate) fn automatic_hyphen_delete(before:&str,raw:&str,index:usize,backspace:bool)->Option<(String,usize)>{
    if !before.is_ascii()||before.len()!=raw.len()+1 || index>=before.len()
        || before.as_bytes().get(index)!=Some(&b'-'){return None;}
    let mut without=before.to_owned();
    without.remove(index);
    if without!=raw{return None;}
    let digit=if backspace{index.checked_sub(1)?}else{index};
    if !raw.as_bytes().get(digit).is_some_and(u8::is_ascii_digit){return None;}
    without.remove(digit);
    Some((without,digit))
}

/// Capture the selection before TextEdit collapses it during a delete.
pub(crate) fn separator_cursor_before_edit(ui:&Ui)->Option<(egui::Id,egui::text::CCursorRange)>{
    let id=ui.ctx().memory(|memory|memory.focused())?;
    let state=egui::TextEdit::load_state(ui.ctx(),id)?;
    Some((id,state.cursor.char_range()?))
}

/// Undo/redo restores a native text-and-selection snapshot. Reformatting
/// a restored legacy draft would change that snapshot and invalidate redo.
pub(crate) fn separator_history_shortcut_only(ui:&Ui)->bool{
    ui.input(|input|{
        let mut history=false;
        for event in &input.events{
            match event{
                egui::Event::Key{key,pressed:true,modifiers,..}
                    if (*key==egui::Key::Z && modifiers.matches_logically(egui::Modifiers::COMMAND))
                    || ((*key==egui::Key::Y && modifiers.matches_logically(egui::Modifiers::COMMAND))
                        || (*key==egui::Key::Z && modifiers.matches_logically(egui::Modifiers::SHIFT|egui::Modifiers::COMMAND)))=>{
                    history=true;
                }
                egui::Event::Key{pressed:true,..}|egui::Event::Text(_)|egui::Event::Paste(_)
                    |egui::Event::Cut|egui::Event::Ime(_)=>return false,
                _=>{}
            }
        }
        history
    })
}

fn normalize_phone_edit(ui:&Ui,value:&mut String,before:&str,before_cursor:Option<(egui::Id,egui::text::CCursorRange)>,response:&Response){
    if !response.changed()||separator_history_shortcut_only(ui){return;}
    // A typed separator belongs to the editor, including a trailing dash and
    // ambiguous 3/4-digit area-code groups. Keep native cursor/delete behavior
    // until this draft is cleared or replaced. Never persist the phone text.
    let key=response.id.with("manual-phone-separators");
    let replaced=before_cursor.as_ref().is_some_and(|(id,range)|{
        *id==response.id && range.primary.index.min(range.secondary.index)==0
            && range.primary.index.max(range.secondary.index)==before.chars().count()
    });
    let continuing=!replaced && ui.ctx().data(|data|
        data.get_temp::<egui::Id>(key)==Some(egui::Id::new(before)));
    let explicit=value.contains('-') && ui.input(|input|input.events.iter().any(|event|
        matches!(event,egui::Event::Text(s)|egui::Event::Paste(s) if s.contains('-'))));
    if (explicit||continuing) && value.bytes().all(|b|b.is_ascii_digit()||b==b'-'){
        ui.ctx().data_mut(|data|{
            if value.contains('-'){data.insert_temp(key,egui::Id::new(value.as_str()));}
            else{data.remove::<egui::Id>(key);}
        });
        return;
    }
    ui.ctx().data_mut(|data|data.remove::<egui::Id>(key));
    normalize_hyphen_edit(ui,value,before,before_cursor,response,formatted_phone_input,phone_separator_delete);
}

/// Shared live hyphen insertion, selection remapping and single-separator
/// deletion. The field owner supplies its format and automatic-delete policy.
pub(crate) fn normalize_hyphen_edit(
    ui:&Ui,value:&mut String,before:&str,before_cursor:Option<(egui::Id,egui::text::CCursorRange)>,response:&Response,
    format:impl Fn(&str)->Option<String>,
    delete_separator:impl Fn(&str,&str,usize,bool)->Option<(String,usize)>
){
    if !response.changed()||separator_history_shortcut_only(ui){return;}
    let deletion=ui.input(|input|{
        let mut keys=input.events.iter().filter_map(|event|match event{
            egui::Event::Key{key,pressed:true,modifiers,..}
                if !modifiers.command&&!modifiers.ctrl&&!modifiers.alt&&!modifiers.shift
                && matches!(key,egui::Key::Backspace|egui::Key::Delete)=>
                    Some(*key==egui::Key::Backspace),
            _=>None,
        });
        let key=keys.next()?;
        // Do not infer a deletion from mixed input events.
        if keys.next().is_some()||input.events.iter().any(|e|matches!(e,egui::Event::Text(_)|egui::Event::Paste(_)|egui::Event::Cut|egui::Event::Ime(_))){None}else{Some(key)}
    });
    let mut corrected_cursor=None;
    if response.has_focus(){
        if let Some(backspace)=deletion.filter(|_|before_cursor.as_ref().is_some_and(|(id,range)|
            *id==response.id && range.primary.index==range.secondary.index)){
            if let Some(range)=egui::TextEdit::load_state(ui.ctx(),response.id)
                .and_then(|state|state.cursor.char_range()){
                if range.primary.index==range.secondary.index{
                    let old=before_cursor.as_ref().map(|(_,r)|r.primary.index);
                    let expected=if backspace{range.primary.index.checked_add(1)}else{Some(range.primary.index)};
                    if old==expected{
                        if let Some((edited,index))=delete_separator(before,value,range.primary.index,backspace){
                            *value=edited;
                            corrected_cursor=Some(index);
                        }
                    }
                }
            }
        }
    }
    let Some(next)=format(value) else{return;};
    if *value==next&&corrected_cursor.is_none(){return;}
    if response.has_focus(){
        if let Some(mut state)=egui::TextEdit::load_state(ui.ctx(),response.id){
            if let Some(mut range)=state.cursor.char_range(){
                range.primary=egui::text::CCursor::new(
                    digit_cursor_after_format(value,&next,corrected_cursor.unwrap_or(range.primary.index),'-'));
                range.secondary=egui::text::CCursor::new(
                    digit_cursor_after_format(value,&next,corrected_cursor.unwrap_or(range.secondary.index),'-'));
                state.cursor.set_char_range(Some(range));
                state.store(ui.ctx(),response.id);
            }
        }
    }
    *value=next;
    ui.ctx().request_repaint();
}

/// Phone forms retain the geometry and permission scope of the original field.
pub(crate) fn phone_field(ui:&mut Ui,value:&mut String,width:f32,enabled:Option<bool>)->Response{
    let before=value.clone();
    let before_cursor=separator_cursor_before_edit(ui);
    let response=match enabled{
        Some(enabled)=>compact_text_field(ui,value,width,enabled),
        None=>flexible_text_field(ui,value,width,""),
    };
    normalize_phone_edit(ui,value,&before,before_cursor,&response);
    response
}

#[cfg(test)]
mod phone_format_tests{
    use super::*;
    #[test]
    fn domestic_phone_formats_are_lossless_and_idempotent(){
        for (raw,expected) in [
            ("01055555555","010-5555-5555"),("010-5555-5555","010-5555-5555"),
            ("010 5555 5555","010-5555-5555"),("010 0000 0000","010-0000-0000"),
            ("(02)111-1111","02-111-1111"),("02)111-1111","02-111-1111"),
            ("02111-1111","02-111-1111"),("02.111.1111","02-111-1111"),
            ("02 111 1111","02-111-1111"),("（031）123-4567","031-123-4567"),
            ("010)5555-5555","010-5555-5555"),("021234567","02-123-4567"),
            ("0212345678","02-1234-5678"),("0311234567","031-123-4567"),
            ("03112345678","031-1234-5678"),("07012345678","070-1234-5678"),
            ("050512345678","0505-1234-5678"),("15881234","1588-1234"),
            ("",""),("010","010"),("0105","010-5"),("01055555","010-5555-5"),
        ]{
            let formatted=formatted_phone_input(raw).unwrap();
            assert_eq!(formatted,expected);
            assert_eq!(formatted_phone_input(&formatted).as_deref(),Some(expected));
            assert_eq!(raw.chars().filter(char::is_ascii_digit).collect::<String>(),
                formatted.chars().filter(char::is_ascii_digit).collect::<String>());
        }
    }
    #[test]
    fn unsupported_contacts_are_not_rewritten(){
        for raw in ["+82 10 1234 5678","010-1234-5678 / 02-123-4567",
            "010123456789","010-abc-5678","02-1234-5678 내선 12"]{
            assert_eq!(formatted_phone_input(raw),None);
        }
    }
    #[test]
    fn separator_delete_removes_the_adjacent_digit_in_either_direction(){
        let before="010-5555-1234";
        assert_eq!(phone_separator_delete(before,"0105555-1234",3,true),
            Some(("015555-1234".into(),2)));
        assert_eq!(phone_separator_delete(before,"0105555-1234",3,false),
            Some(("010555-1234".into(),3)));
        assert_eq!(phone_separator_delete(before,"010-55551234",8,true),
            Some(("010-5551234".into(),7)));
        assert_eq!(phone_separator_delete(before,"010-55551234",8,false),
            Some(("010-5555234".into(),8)));
        assert_eq!(phone_separator_delete(before,"010-555-1234",7,false),None);
    }

    // Drive native egui events through both shared editor entry points.
    fn render_phone(ctx:&egui::Context,value:&mut String,events:Vec<egui::Event>,inline:bool)->egui::Id{
        let mut id=None;
        let _=ctx.run(egui::RawInput{events,..Default::default()},|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                let response=if inline{
                    let (rect,_)=ui.allocate_exact_size(Vec2::new(260.0,theme::INPUT_HEIGHT),egui::Sense::hover());
                    reception_recipient_inline_cell_editor(ui,rect,rect,value,false,None,true,false)
                }else{phone_field(ui,value,260.0,None)};
                id=Some(response.id);
            });
        });
        id.unwrap()
    }
    fn select_phone(ctx:&egui::Context,id:egui::Id,start:usize,end:usize){
        ctx.memory_mut(|memory|memory.request_focus(id));
        let mut state=egui::TextEdit::load_state(ctx,id).expect("phone editor state");
        let mut range=egui::text::CCursorRange::one(egui::text::CCursor::new(end));
        range.secondary=egui::text::CCursor::new(start);
        state.cursor.set_char_range(Some(range));
        state.store(ctx,id);
    }
    fn key_event(key:egui::Key)->egui::Event{
        egui::Event::Key{key,physical_key:None,pressed:true,repeat:false,modifiers:egui::Modifiers::NONE}
    }
    #[test]
    fn manual_phone_separators_survive_each_keystroke_and_full_replacement(){
        for inline in [false,true]{
            for number in ["010-1234-5678","02-1234-5678","031-123-4567","1588-1234"]{
                let ctx=crate::ui_test_support::test_context();
                let mut value=String::new();
                let id=render_phone(&ctx,&mut value,vec![],inline);
                select_phone(&ctx,id,0,0);
                for (i,ch) in number.chars().enumerate(){
                    render_phone(&ctx,&mut value,vec![egui::Event::Text(ch.to_string())],inline);
                    assert_eq!(value,&number[..=i]);
                    assert_eq!(egui::TextEdit::load_state(&ctx,id).unwrap().cursor.char_range().unwrap().primary.index,i+1);
                }
                select_phone(&ctx,id,0,value.len());
                render_phone(&ctx,&mut value,vec![egui::Event::Paste("01012345678".into())],inline);
                assert_eq!(value,"010-1234-5678");
            }
        }
    }
    #[test]
    fn deleting_a_manual_phone_separator_preserves_adjacent_digits(){
        for inline in [false,true]{
            for (key,index) in [(egui::Key::Backspace,9),(egui::Key::Delete,8)]{
                let ctx=crate::ui_test_support::test_context();
                let mut value=String::new();
                let id=render_phone(&ctx,&mut value,vec![],inline);
                select_phone(&ctx,id,0,0);
                render_phone(&ctx,&mut value,vec![egui::Event::Paste("010-1234-".into())],inline);
                assert_eq!(value,"010-1234-");
                render_phone(&ctx,&mut value,vec![egui::Event::Text("5".into())],inline);
                select_phone(&ctx,id,index,index);
                render_phone(&ctx,&mut value,vec![key_event(key)],inline);
                assert_eq!(value,"010-12345");
            }
        }
    }
    #[test]
    fn native_phone_paste_selection_and_middle_edit(){
        for inline in [false,true]{
            let ctx=crate::ui_test_support::test_context();
            let mut value=String::new();
            let id=render_phone(&ctx,&mut value,vec![],inline);
            select_phone(&ctx,id,0,0);
            render_phone(&ctx,&mut value,vec![egui::Event::Paste("(02)111-1111".into())],inline);
            assert_eq!(value,"02-111-1111");
            select_phone(&ctx,id,0,value.len());
            render_phone(&ctx,&mut value,vec![egui::Event::Paste("010 0000 0000".into())],inline);
            assert_eq!(value,"010-0000-0000");
            select_phone(&ctx,id,4,8);
            render_phone(&ctx,&mut value,vec![egui::Event::Paste("1234".into())],inline);
            assert_eq!(value,"010-1234-0000");
            select_phone(&ctx,id,5,6);
            render_phone(&ctx,&mut value,vec![egui::Event::Text("9".into())],inline);
            assert_eq!(value,"010-1934-0000");
            assert_eq!(egui::TextEdit::load_state(&ctx,id).unwrap().cursor.char_range().unwrap().primary.index,6);
            select_phone(&ctx,id,0,value.len());
            render_phone(&ctx,&mut value,vec![key_event(egui::Key::Backspace)],inline);
            assert!(value.is_empty());
        }
    }
    #[test]
    fn native_phone_backspace_and_delete_cross_automatic_separator(){
        for inline in [false,true]{
            for (key,index,expected) in [
                (egui::Key::Backspace,9,"010-555-1234"),
                (egui::Key::Delete,8,"010-5555-234"),
                (egui::Key::Delete,3,"010-555-1234"),
            ]{
                let ctx=crate::ui_test_support::test_context();
                let mut value="010-5555-1234".to_owned();
                let id=render_phone(&ctx,&mut value,vec![],inline);
                select_phone(&ctx,id,index,index);
                render_phone(&ctx,&mut value,vec![key_event(key)],inline);
                // 010 always uses a four-digit middle group, even while incomplete.
                let expected=formatted_phone_input(expected).unwrap();
                assert_eq!(value,expected,"{key:?} at {index}");
            }
        }
    }

    #[test]
    fn deleting_selected_separator_does_not_remove_unselected_digits(){
        for inline in [false,true]{
            for key in [egui::Key::Delete,egui::Key::Backspace]{
                let ctx=crate::ui_test_support::test_context();
                let mut value="010-5555-1234".to_owned();
                let id=render_phone(&ctx,&mut value,vec![],inline);
                select_phone(&ctx,id,3,4);
                render_phone(&ctx,&mut value,vec![key_event(key)],inline);
                assert_eq!(value,"010-5555-1234","{key:?} must not delete an unselected digit");
            }
        }
    }
    fn phone_history_event(key:egui::Key,shift:bool)->egui::Event{
        egui::Event::Key{key,physical_key:None,pressed:true,repeat:false,
            modifiers:egui::Modifiers{ctrl:true,command:true,shift,..Default::default()}}
    }
    #[test]
    fn native_phone_undo_redo_preserves_original_and_formatted_paste(){
        for inline in [false,true]{
            // A legacy draft can be stored without hyphens. Undo must
            // restore that exact snapshot so native redo remains available.
            for original in ["","021111111","02-111-1111"]{
                for (redo,shift) in [(egui::Key::Y,false),(egui::Key::Z,true)]{
                    let ctx=crate::ui_test_support::test_context();
                    let mut value=original.to_owned();
                    let id=render_phone(&ctx,&mut value,vec![],inline);
                    select_phone(&ctx,id,0,value.len());
                    render_phone(&ctx,&mut value,vec![],inline);
                    render_phone(&ctx,&mut value,vec![egui::Event::Paste("010 0000 0000".into())],inline);
                    assert_eq!(value,"010-0000-0000");
                    render_phone(&ctx,&mut value,vec![phone_history_event(egui::Key::Z,false)],inline);
                    assert_eq!(value,original,"undo must preserve the original text");
                    render_phone(&ctx,&mut value,vec![phone_history_event(redo,shift)],inline);
                    assert_eq!(value,"010-0000-0000","redo must restore the formatted paste");
                }
            }
        }
    }
    #[test]
    fn native_phone_undo_redo_preserves_boundary_delete_and_middle_edit(){
        for inline in [false,true]{
            for (start,end,event,expected) in [
                (8,8,key_event(egui::Key::Delete),"010-5555-234"),
                (9,9,key_event(egui::Key::Backspace),"010-5551-234"),
                (5,6,egui::Event::Text("9".into()),"010-5955-1234"),
            ]{
                let ctx=crate::ui_test_support::test_context();
                let original="010-5555-1234";
                let mut value=original.to_owned();
                let id=render_phone(&ctx,&mut value,vec![],inline);
                select_phone(&ctx,id,start,end);
                render_phone(&ctx,&mut value,vec![],inline);
                render_phone(&ctx,&mut value,vec![event],inline);
                assert_eq!(value,expected);
                let edited_cursor=egui::TextEdit::load_state(&ctx,id).unwrap().cursor.char_range().unwrap();
                render_phone(&ctx,&mut value,vec![phone_history_event(egui::Key::Z,false)],inline);
                assert_eq!(value,original);
                let restored=egui::TextEdit::load_state(&ctx,id).unwrap().cursor.char_range().unwrap();
                assert_eq!((restored.secondary.index,restored.primary.index),(start,end));
                render_phone(&ctx,&mut value,vec![phone_history_event(egui::Key::Y,false)],inline);
                assert_eq!(value,expected);
                let restored=egui::TextEdit::load_state(&ctx,id).unwrap().cursor.char_range().unwrap();
                assert_eq!((restored.secondary.index,restored.primary.index),
                    (edited_cursor.secondary.index,edited_cursor.primary.index));
            }
        }
    }
    #[test]
    fn phone_cursor_preserves_digit_position_and_separator_deletion(){
        assert_eq!(digit_cursor_after_format("01055555555","010-5555-5555",11,'-'),13);
        assert_eq!(digit_cursor_after_format("0105555-5555","010-5555-5555",3,'-'),3);
        assert_eq!(digit_cursor_after_format("010-55555555","010-5555-5555",4,'-'),4);
        assert_eq!(digit_cursor_after_format("01055555555","010-5555-5555",5,'-'),6);
    }
}

/// Uses the same height, font and focus styling for every single-line field.
/// Disabled preview controls cannot edit business data.
pub(crate) fn field(ui: &mut Ui, value: &mut String, kind: FieldKind, enabled: bool) -> Response {
    field_with_width(ui,value,kind,enabled,kind.preferred_width())
}

fn field_with_width(ui:&mut Ui,value:&mut String,kind:FieldKind,enabled:bool,preferred:f32)->Response{
    let width=form_field_width(ui,preferred);
    let semantic=match kind {
        FieldKind::Money=>Some(typography::DataValueKind::Money),
        #[cfg(test)]
        FieldKind::Quantity=>Some(typography::DataValueKind::Quantity),
        #[cfg(test)]
        FieldKind::Telephone=>Some(typography::DataValueKind::Phone),
        #[cfg(test)]
        _=>None,
    };
    let editor_font=semantic.map_or(
        typography::input_control_font(),
        |role|typography::data_value_font(role,typography::DataValueContext::Form)
    );
    let field=form_singleline_editor(ui,value,editor_font,width,
        semantic.map_or(Align::LEFT,typography::data_value_align));
    allocate_singleline_field(ui,Vec2::new(width,theme::INPUT_HEIGHT),field,Some(enabled))
}

/// UI-only money input: keep the 36pt shared money field and semantic font.
/// Thousands separators are visible during typing, not only after blur.
/// The native business command remains responsible for validating saved values.
pub(crate) fn parse_money_input(raw:&str)->Option<i64>{
    let digits=raw.trim().replace(',',"");
    if digits.is_empty() || !digits.bytes().all(|b|b.is_ascii_digit()){
        return None;
    }
    digits.parse::<i64>().ok()
        .filter(|value|*value<=9_007_199_254_740_991)
}

/// Format digits without changing their numeric meaning or stripping leading
/// zeros while the employee is still typing. Empty is an unset price.
fn formatted_money_input(raw:&str)->Option<String>{
    let digits=raw.trim().replace(',',"");
    if digits.is_empty(){return Some(String::new());}
    parse_money_input(&digits)?;
    let mut formatted=String::with_capacity(digits.len()+digits.len()/3);
    for (index,digit) in digits.bytes().enumerate(){
        if index>0 && (digits.len()-index)%3==0{
            formatted.push(',');
        }
        formatted.push(digit as char);
    }
    Some(formatted)
}

/// Remap a caret or selection endpoint using the number of digits before it.
/// This works when a separator appears *before* a selection, so inserting
/// digits in the middle does not jump the cursor to the end of the input.
fn money_cursor_after_format(raw:&str,formatted:&str,old_index:usize)->usize{
    digit_cursor_after_format(raw,formatted,old_index,',')
}

fn digit_cursor_after_format(raw:&str,formatted:&str,old_index:usize,separator:char)->usize{
    let before=raw.chars().take(old_index).filter(char::is_ascii_digit).count();
    if before==0{return 0;}
    let mut seen=0;
    let mut target=formatted.chars().count();
    for (index,c) in formatted.chars().enumerate(){
        if c.is_ascii_digit(){
            seen+=1;
            if seen==before {
                target=index+1;
                break;
            }
        }
    }
    // When the caret was just after an existing separator, keep it there.
    if raw.chars().nth(old_index.saturating_sub(1))==Some(separator)
        && formatted.chars().nth(target)==Some(separator){
        target+=1;
    }
    target
}
pub(crate) fn money_field(ui:&mut Ui,value:&mut String,enabled:bool)->Response {
    let before=value.clone();
    let response=field(ui,value,FieldKind::Money,enabled);
    normalize_money_edit(ui,value,&before,&response);
    response
}

/// Explicit-width money field for forms that align unlike control types.
/// Formatting, typography and focus behavior are identical to money_field.
pub(crate) fn money_field_sized(ui:&mut Ui,value:&mut String,width:f32,enabled:bool)->Response{
    let before=value.clone();
    let response=field_with_width(ui,value,FieldKind::Money,enabled,width);
    normalize_money_edit(ui,value,&before,&response);
    response
}

/// One live formatting/caret path for forms and exact-rect worksheet cells.
fn normalize_money_edit(ui:&Ui,value:&mut String,before:&str,response:&Response){
    // Never persist display punctuation as an alternative business value.
    let formatted=formatted_money_input(value);
    let next=formatted.unwrap_or_else(||before.to_owned());
    if *value!=next{
        let raw=value.clone();
        if response.has_focus(){
            if let Some(mut state)=egui::TextEdit::load_state(ui.ctx(),response.id){
                if let Some(mut range)=state.cursor.char_range(){
                    range.primary=egui::text::CCursor::new(
                        money_cursor_after_format(
                            &raw,&next,range.primary.index
                        )
                    );
                    range.secondary=egui::text::CCursor::new(
                        money_cursor_after_format(
                            &raw,&next,range.secondary.index
                        )
                    );
                    state.cursor.set_char_range(Some(range));
                    state.store(ui.ctx(),response.id);
                }
            }
        }
        *value=next;
        ui.ctx().request_repaint();
    }
}

/// Canonical numeric draft text, shared by resting and focused cells.
/// No currency suffix enters the native business value.
pub(crate) fn money_edit_text(amount:i64)->String{
    formatted_money_input(&amount.to_string()).unwrap_or_else(||amount.to_string())
}

// Reception money uses a fixed gap, independent of the numeric glyphs.
pub(crate) const RECEPTION_MONEY_UNIT_GAP:f32=theme::SPACE_4;
const RECEPTION_ITEM_MONEY_UNIT_INSET:f32=theme::SPACE_4;
pub(crate) const RECEPTION_MONEY_PENDING:&str="—";

pub(crate) fn money_unit_left(right:f32,right_inset:f32,unit_width:f32)->f32{
    right-right_inset-unit_width
}

fn money_value_margin_width(unit_width:f32,right_inset:f32,unit_gap:f32)->i8{
    (unit_width+right_inset+unit_gap).ceil().clamp(0.0,127.0) as i8
}

fn money_unit_margin(
    ui:&Ui,unit:&str,font:egui::FontId,right_inset:f32,unit_gap:f32,
    mut margin:egui::Margin
)->(egui::Margin,std::sync::Arc<egui::Galley>){
    let galley=ui.painter().layout_no_wrap(unit.to_owned(),font,theme::text_ink(theme::TextRole::Value,theme::TextState::Normal));
    margin.right=money_value_margin_width(galley.size().x,right_inset,unit_gap);
    margin.top=2;
    margin.bottom=2;
    (margin,galley)
}

fn paint_money_unit(ui:&Ui,rect:Rect,galley:std::sync::Arc<egui::Galley>,right_inset:f32,form:bool){
    let pos=egui::pos2(money_unit_left(rect.right(),right_inset,galley.size().x),
        if form{rect.top()+typography::control_text_baseline_y(ui,rect.height(),&galley)}
        else{rect.center().y-galley.size().y/2.0});
    ui.painter().with_shared_clip(rect.intersect(ui.clip_rect()))
        .galley(pos,galley,theme::text_ink(theme::TextRole::Value,theme::TextState::Normal));
}

/// Shared money widget construction. Both allocated form fields and
/// exact-rectangle worksheet overlays use the same text and suffix geometry.
fn money_text_edit_with_unit<'a>(
    ui:&Ui,value:&'a mut String,font:egui::FontId,width:f32,
    unit:&str,right_inset:f32,unit_gap:f32,margin:egui::Margin,form:bool
)->(egui::TextEdit<'a>,std::sync::Arc<egui::Galley>){
    let (margin,galley)=money_unit_margin(ui,unit,font.clone(),right_inset,unit_gap,margin);
    // Worksheet editing retains the existing shared display/overlay baseline.
    let margin=if form{typography::form_input_margin_for_font(ui,font.clone(),margin)}else{margin};
    let edit=singleline_editor(value,font,width,Align::RIGHT,margin);
    (edit,galley)
}

/// Price-table variant of the same shared money editor. The won unit is
/// a non-editable suffix inside the context-sized field, never part of the stored
/// number. Reserve its actual rendered width in the TextEdit's right margin:
/// the caret and selection cannot cover the suffix. Numeric glyphs retain
/// the size of their presentation context and live comma formatting.
///
/// `unit_right_inset` is relative to the field's right edge (6pt in the
/// product grid, whose field ends 2pt before the 8pt read-only money anchor).
pub(crate) fn money_field_with_unit(
    ui:&mut Ui,value:&mut String,enabled:bool,
    unit:&str,unit_right_inset:f32,context:typography::DataValueContext
)->Response{
    let before=value.clone();
    let preferred=if context==typography::DataValueContext::Table{theme::WORKSHEET_MONEY_EDITOR_WIDTH}
        else{FieldKind::Money.preferred_width()};
    let width=form_field_width(ui,preferred);
    let (edit,unit_galley)=money_text_edit_with_unit(
        ui,value,typography::data_value_font(typography::DataValueKind::Money,context),width,unit,unit_right_inset,
        0.0,typography::form_input_text_margin(),context==typography::DataValueContext::Form
    );
    let response=allocate_singleline_field(ui,Vec2::new(width,theme::INPUT_HEIGHT),edit,Some(enabled));
    normalize_money_edit(ui,value,&before,&response);
    paint_money_unit(ui,response.rect,unit_galley,unit_right_inset,context==typography::DataValueContext::Form);
    response
}

/// Shared single-line free-text editor for inline manual cells and search.
/// Uses the same font, internal margin and height as the standard field role.
pub(crate) fn flexible_text_field(
    ui:&mut Ui, value:&mut dyn egui::TextBuffer, width:f32, placeholder:&str
)->Response {
    flexible_text_field_with_required(ui,value,width,placeholder,false)
}

/// Preserve native selection ink: egui's selection.stroke also colors
/// selected text. Required inputs replace the native frame at its original
/// background paint position, without changing native editing or geometry.
pub(crate) fn flexible_text_field_with_required(
    ui:&mut Ui,value:&mut dyn egui::TextBuffer,width:f32,placeholder:&str,required:bool
)->Response{
    let width=form_field_width(ui,width);
    let mutable=value.is_mutable();
    let edit=form_singleline_editor(ui,value,typography::input_control_font(),width,Align::LEFT).hint_text(input_placeholder(placeholder));
    let size=Vec2::new(width,theme::INPUT_HEIGHT);
    if mutable{allocate_singleline_field_with_required(ui,size,edit,required)}
    else{allocate_singleline_field(ui,size,edit,None)}
}

/// One owner for the normal, focused and required perimeter, including explicit-ID
/// suggestion fields. Replace the background in place; never add an overlay.
fn allocate_singleline_field_with_required(
    ui:&mut Ui,size:Vec2,edit:egui::TextEdit<'_>,required:bool
)->Response{
    let fill=ui.visuals().text_edit_bg_color();
    let background=ui.painter().add(egui::Shape::Noop);
    let response=allocate_singleline_field(ui,size,edit.frame(false),None);
    let rest=ui.style().interact(&response).bg_stroke;
    ui.painter().set(background,crate::highlight::form_input_frame(
        response.rect,fill,rest,required,response.has_focus()));
    response
}

/// Fixed-width digit groups, independent of business validity or lookup.
#[derive(Clone,Copy)]
pub(crate) enum FixedHyphenPattern{BusinessNumber,CalendarDate}
impl FixedHyphenPattern{
    fn format(self,raw:&str)->Option<String>{
        let (first,second,max)=match self{Self::BusinessNumber=>(3,5,10),Self::CalendarDate=>(4,6,8)};
        if !raw.chars().all(|c|c.is_ascii_digit()||c=='-'||c.is_whitespace()){return None;}
        let mut formatted=String::with_capacity(max+2);
        for (i,c) in raw.chars().filter(char::is_ascii_digit).enumerate(){
            if i>=max{return None;}
            if i==first||i==second{formatted.push('-');}
            formatted.push(c);
        }
        Some(formatted)
    }
}

/// Native text editing and shared caret/separator handling. Reject an
/// oversized or unsupported edit as a whole rather than silently truncating
/// a pasted identifier/date. Existing values are never formatted on paint.
pub(crate) fn fixed_hyphen_field(
    ui:&mut Ui,value:&mut String,width:f32,pattern:FixedHyphenPattern,required:bool
)->Response{
    let before=value.clone();
    let before_cursor=separator_cursor_before_edit(ui);
    let response=flexible_text_field_with_required(ui,value,width,"",required);
    if !response.enabled()||!response.changed(){return response;}
    if pattern.format(value).is_none(){
        // Allow a legacy malformed value to be corrected by deletion; do
        // not accept new malformed content or truncate a longer number.
        let repairing=pattern.format(&before).is_none()
            &&value.chars().count()<before.chars().count()
            &&ui.input(|input|!input.events.iter().any(|event|
                matches!(event,egui::Event::Text(_)|egui::Event::Paste(_)|egui::Event::Ime(_))));
        if !repairing{
            *value=before;
            if let Some((id,range))=before_cursor.filter(|(id,_)|*id==response.id){
                if let Some(mut state)=egui::TextEdit::load_state(ui.ctx(),id){
                    state.cursor.set_char_range(Some(range));
                    state.store(ui.ctx(),id);
                }
            }
            ui.ctx().request_repaint();
        }
        return response;
    }
    normalize_hyphen_edit(ui,value,&before,before_cursor,&response,
        |raw|pattern.format(raw),
        |old,raw,index,backspace|{
            if pattern.format(old).as_deref()!=Some(old){return None;}
            automatic_hyphen_delete(old,raw,index,backspace)
        });
    response
}

/// Editable registry cell: the grid already supplies the resting border.
pub(crate) fn registry_text_field(ui:&mut Ui,value:&mut String,width:f32,margin:egui::Margin)->Response{
    let height=ui.max_rect().height();
    let mut layouter=typography::registry_input_galley;
    let edit=singleline_editor(value,egui::TextStyle::Body,width,Align::LEFT,
        margin).frame(false).layouter(&mut layouter);
    allocate_singleline_field(ui,Vec2::new(width,height),edit,None)
}

/// Shared native IME guard: composition and commit passes retain their keys.
pub(crate) fn suggestion_ime_state(ctx:&egui::Context,focused:bool,was_composing:bool)->(bool,bool){
    let mut ime_event=false;
    let mut composing=was_composing&&focused;
    if focused{
        ctx.input(|i|{
            for event in &i.events{
                if let egui::Event::Ime(ime)=event{
                    ime_event=true;
                    match ime{
                        egui::ImeEvent::Enabled=>composing=true,
                        egui::ImeEvent::Preedit(text)=>composing=!text.is_empty(),
                        egui::ImeEvent::Commit(_)|egui::ImeEvent::Disabled=>composing=false,
                    }
                }
            }
        });
    }
    let ime_guard=(was_composing&&focused)||composing||ime_event;
    (composing,ime_guard)
}

/// Same native editor geometry; explicit ID lets the suggestion owner
/// consume navigation keys before TextEdit handles them.
pub(crate) fn suggestion_text_field(ui:&mut Ui,value:&mut String,width:f32,registry_margin:Option<egui::Margin>,
    id:egui::Id,ime_guard:bool)->Response{
    suggestion_text_field_inner(ui,value,width,registry_margin,id,ime_guard,"",false)
}
pub(crate) fn suggestion_text_field_with_hint(ui:&mut Ui,value:&mut String,width:f32,
    id:egui::Id,ime_guard:bool,hint:&str,required:bool)->Response{
    suggestion_text_field_inner(ui,value,width,None,id,ime_guard,hint,required)
}
fn suggestion_text_field_inner(ui:&mut Ui,value:&mut String,width:f32,registry_margin:Option<egui::Margin>,
    id:egui::Id,ime_guard:bool,hint:&str,required:bool)->Response{
    let inline=registry_margin.is_some();
    let height=if inline{ui.max_rect().height()}else{theme::INPUT_HEIGHT};
    let width=if inline{width}else{form_field_width(ui,width)};
    let margin=registry_margin.unwrap_or_else(||typography::form_input_margin_for_font(ui,typography::input_control_font(),typography::form_input_text_margin()));
    let mut edit=singleline_editor(value,typography::input_control_font(),width,Align::LEFT,
        margin).frame(!inline).id(id);
    let mut layouter=typography::registry_input_galley;
    if inline{edit=edit.layouter(&mut layouter);}
    if !hint.is_empty(){edit=edit.hint_text(input_placeholder(hint));}
    if ime_guard{edit=edit.return_key(None::<egui::KeyboardShortcut>);}
    let size=Vec2::new(width,height);
    if inline{allocate_singleline_field(ui,size,edit,None)}
    else{allocate_singleline_field_with_required(ui,size,edit,required)}
}

/// Shared date text field used inside the management date-group master.
/// The caller owns navigation, parsing and validation; this component owns
/// the centered, frameless editor, proportional date face and caret margin.
pub(crate) fn management_date_text_field(
    ui:&mut Ui,value:&mut String,width:f32,height:f32,hint:&str
)->Response{
    management_date_text_field_impl(ui,value,width,height,hint,None)
}

pub(crate) fn management_date_text_field_impl(
    ui:&mut Ui,value:&mut String,width:f32,height:f32,hint:&str,limit:Option<usize>
)->Response{
    let mut edit=singleline_editor(value,typography::date_control_font(),
        width,Align::Center,typography::management_date_text_margin(ui.ctx()))
        .frame(false).hint_text(input_placeholder(hint));
    if let Some(limit)=limit{edit=edit.char_limit(limit);}
    allocate_singleline_field(ui,Vec2::new(width,height),edit,None)
}

#[cfg(test)]
mod shared_singleline_allocation_tests{
    use super::*;

    #[test]
    fn shared_allocation_preserves_native_id_geometry_and_permission_scope(){
        for permission in [None,Some(true),Some(false)]{
            let ctx=test_context();
            let mut value="12,345".to_owned();
            let mut results=Vec::new();
            for shared in [false,true]{
                let _=ctx.run(egui::RawInput::default(),|ctx|{
                    egui::CentralPanel::default().show(ctx,|ui|{
                        let size=Vec2::new(112.0,theme::INPUT_HEIGHT);
                        let edit=singleline_editor(&mut value,typography::data_value_font(typography::DataValueKind::Money,typography::DataValueContext::Form),
                            size.x,Align::RIGHT,typography::form_input_text_margin());
                        let response=if shared{
                            allocate_singleline_field(ui,size,edit,permission)
                        }else if let Some(enabled)=permission{
                            ui.add_enabled_ui(enabled,|slot|slot.shared_add_sized(size,edit)).inner
                        }else{
                            ui.shared_add_sized(size,edit)
                        };
                        results.push((response.id,response.rect,response.enabled(),
                            ui.available_rect_before_wrap().min));
                    });
                });
            }
            assert_eq!(results[0],results[1]);
            assert_eq!(results[1].1.height(),theme::INPUT_HEIGHT);
            assert_eq!(results[1].2,permission.unwrap_or(true));
            assert_eq!(value,"12,345");
        }
    }

    #[test]
    fn native_minimum_height_survives_content_fitted_window_first_pass(){
        let ctx=test_context();
        let mut value=String::new();
        for enabled in [true,false]{
            for _ in 0..3{
                let _=ctx.run(egui::RawInput{
                    screen_rect:Some(Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(800.0,600.0))),
                    ..Default::default()
                },|ctx|{
                    // No page-size assumptions: use the same compact popup
                    // form with a horizontal label/input and nested tag entry.
                    crate::popup::modal_window(ctx,"검증","input-first-pass",
                        ctx.content_rect()).show(ctx,|ui|{
                        ui.add_enabled_ui(enabled,|ui|{
                            let response=crate::popup::modal_compact_text_field(
                                ui,"검증",&mut value,"입력");
                            assert!(response.rect.height()+0.5>=theme::INPUT_HEIGHT,
                                "actual popup input: {:?}",response.rect);
                        });
                    });
                });
            }
        }
    }
}

/// Single native multiline constructor. Each caller keeps its existing
/// sizing, frame, input permissions and layout options.
fn multiline_editor<'a>(
    value:&'a mut dyn egui::TextBuffer,width:f32
)->egui::TextEdit<'a>{
    #[cfg_attr(clippy,expect(clippy::disallowed_methods,reason="shared multiline input constructor"))]
    let editor=egui::TextEdit::multiline(value).desired_width(width);
    editor
}

/// Shared multiline editor for long-form messages and management memos.
/// Screens provide only the existing width, row count and optional hint; the
/// native TextEdit retains its standard click, selection and keyboard behavior.
pub(crate) fn multiline_text_field(
    ui:&mut Ui,value:&mut String,enabled:bool,
    desired_width:f32,desired_rows:usize,hint:Option<&str>
)->Response{
    let mut editor=multiline_editor(value,desired_width)
        .desired_rows(desired_rows);
    if let Some(hint)=hint{
        editor=editor.hint_text(input_placeholder(hint));
    }
    crate::highlight_native::fixed_text_edit_geometry(ui,|ui|ui.add_enabled(enabled,editor))
}

/// Inline free-text portion of a protected template. Only ordinary text
/// enters the native buffer; immutable tokens are separate widgets.
pub(crate) fn template_text_segment(
    ui:&mut Ui,value:&mut String,enabled:bool,width:f32,id:egui::Id
)->egui::text_edit::TextEditOutput{
    multiline_editor(value,width).id(id).font(typography::input_control_font())
        .desired_rows(1).min_size(Vec2::ZERO).frame(false).margin(egui::Margin::ZERO)
        .interactive(enabled).show(ui)
}

/// Shared input-role frame for an editor composed of native text segments
/// and immutable inline controls. Read-only preview frames are not inputs.
pub(crate) fn template_editor_surface<R>(
    ui:&mut Ui,width:f32,render:impl FnOnce(&mut Ui)->(R,bool)
)->egui::InnerResponse<R>{
    // Keep the 1pt layout reserve even when the visible outline is 2pt.
    let frame=theme::role_surface_frame(theme::SurfaceRole::Input,theme::VisualState::Normal,theme::CONTROL_RADIUS)
        .inner_margin(theme::SPACE_12 as i8)
        .stroke(Stroke::new(theme::FRAME_STROKE_WIDTH,egui::Color32::TRANSPARENT));
    let inner_width=(width-frame.total_margin().sum().x).max(1.0);
    let editor=frame.show(ui,|surface|{
        surface.apply_shared_width(crate::ui_layout::geometry::CardWidthPolicy::Fixed,inner_width);
        render(surface)
    });
    let (inner,focused)=editor.inner;
    let stroke=crate::highlight::prioritized_stroke(
        Stroke::new(theme::FRAME_STROKE_WIDTH,theme::surface_palette(theme::SurfaceRole::Input,theme::VisualState::Normal).border),
        crate::highlight::States{focused,..Default::default()});
    crate::highlight::paint_parts(ui.painter(),editor.response.rect,
        crate::highlight::Geometry::Control,None,Some(stroke));
    egui::InnerResponse{inner,response:editor.response}
}

/// Shared exact-viewport multiline editor for content-specific text roles.
/// The caller may supply a dedicated font and inset without rebuilding the
/// native TextEdit or bypassing the common input layer.
pub(crate) fn multiline_text_field_sized(
    ui:&mut Ui,value:&mut String,enabled:bool,size:Vec2,
    font:egui::FontId,frame:bool,margin:egui::Margin,desired_rows:usize
)->Response{
    multiline_text_field_sized_with_hint(ui,value,enabled,size,font,frame,margin,desired_rows,None)
}

pub(crate) fn multiline_text_field_sized_with_hint(
    ui:&mut Ui,value:&mut String,enabled:bool,size:Vec2,
    font:egui::FontId,frame:bool,margin:egui::Margin,desired_rows:usize,hint:Option<&str>
)->Response{
    let mut editor=multiline_editor(value,size.x)
        .interactive(enabled)
        .font(font)
        .frame(frame)
        .margin(margin)
        .desired_rows(desired_rows);
    if let Some(hint)=hint{editor=editor.hint_text(input_placeholder(hint));}
    let response=if frame{
        crate::highlight_native::fixed_text_edit_geometry(ui,|ui|ui.shared_add_sized(size,editor))
    }else{ui.shared_add_sized(size,editor)};
    #[cfg(test)]
    crate::ui_test_support::record_highlight_target("multiline input",response.rect,ui.clip_rect());
    #[cfg(test)]
    crate::ui_test_support::record_control_response("multiline input",&response,ui.clip_rect(),None);
    response
}

/// Source-document text styling is shared while the caller supplies its
/// custom layout job and immutable or editable buffer.
pub(crate) fn reception_source_text_edit<'a>(
    buffer:&'a mut dyn egui::TextBuffer,width:f32
)->egui::TextEdit<'a>{
    multiline_editor(buffer,width).frame(false)
        .margin(egui::Margin::same(theme::SOURCE_DOCUMENT_TEXT_MARGIN))
        .font(egui::FontId::proportional(typography::FONT_RECEPTION_SOURCE_TEXT))
}

/// Search inputs are append-first: a normal pointer click to resume an
/// existing filter places the caret after its last Unicode character, even
/// when the click lands over the first character. This does NOT alter ordinary
/// TextEdit or inline editing: double-click selection, dragging, modifier
/// selection and keyboard caret navigation retain their native behavior.
fn management_search_append_click(response:&Response,ui:&Ui,text:&str){
    if !response.clicked_by(egui::PointerButton::Primary)
        || response.double_clicked()
        || response.triple_clicked()
        || response.dragged()
        || ui.input(|input| {
            let modifiers=input.modifiers;
            modifiers.shift || modifiers.ctrl || modifiers.alt || modifiers.mac_cmd
        })
    {
        return;
    }
    if let Some(mut state)=egui::TextEdit::load_state(ui.ctx(),response.id){
        let end=text.chars().count();
        state.cursor.set_char_range(Some(
            egui::text::CCursorRange::one(egui::text::CCursor::new(end))
        ));
        state.store(ui.ctx(),response.id);
        ui.ctx().request_repaint();
    }
}

/// Same shared 36pt search field geometry, but a deliberate end-of-query
/// caret policy instead of TextEdit's pointer-position-based initial caret.
pub(crate) fn management_search_field(
    ui:&mut Ui,text:&mut String,width:f32,placeholder:&str
)->Response {
    let response=flexible_text_field(ui,text,width,placeholder);
    management_search_append_click(&response,ui,text);
    crate::view_state::remember_search_focus(&response);
    response
}

/// The READ and EDIT renderers of recipient fields must use exactly one
/// typography/padding definition. Contact numbers use the same 16pt regular
/// proportional UI family as name, address, message and source text.
fn reception_recipient_text_edit<'a>(
    ui:&Ui,value:&'a mut String,width:f32,active:bool,phone_number:bool
)->egui::TextEdit<'a>{
    let font=if phone_number {
        typography::data_value_font(
            typography::DataValueKind::Phone,
            typography::DataValueContext::Reception
        )
    }else{
        egui::FontId::proportional(typography::FONT_RECEPTION_RECIPIENT_TEXT)
    };
    let input=form_singleline_editor(ui,value,font,width,Align::LEFT);
    if active {
        // TextEdit's native background uses a different square/filled
        // geometry. Let the shared evidence surface own the rounded fill
        // and the outer caller own the common 2pt border instead.
        input.frame(false).text_color(theme::linked_preview_palette().text)
    }else{input}
}

/// Read-only recipient control. The owner alone configures the native editor
/// and places its response; a caller cannot change text style, padding, or frame.
pub(crate) fn reception_recipient_read_field(
    ui:&mut Ui,value:&mut String,width:f32,phone_number:bool,
    role:Option<crate::highlight::Role>,editor_owns:bool
)->Response{
    let edit=reception_recipient_text_edit(ui,value,width,
        role==Some(crate::highlight::Role::LinkedPreview),phone_number);
    let edit=if let Some(role)=role{
        let ink=crate::highlight::palette(role).ink.unwrap_or(theme::text_ink(theme::TextRole::Value,theme::TextState::Normal));
        edit.frame(false).text_color(ink)
    }else if editor_owns{edit.frame(false)}else{edit};
    allocate_singleline_field(ui,Vec2::new(width,theme::INPUT_HEIGHT),edit.interactive(false),None)
}

/// A regression probe may compare native input geometry against the inline editor.
/// The raw builder is deliberately absent from the production public API.
#[cfg(test)]
pub(crate) fn reception_recipient_text_edit_for_test<'a>(
    ui:&Ui,value:&'a mut String,width:f32,active:bool,phone_number:bool
)->egui::TextEdit<'a>{
    reception_recipient_text_edit(ui,value,width,active,phone_number)
}

/// Native sender and address inputs use the same face and placement as the
/// recipient worksheet, without changing their existing edit permissions.
pub(crate) fn reception_party_text_field(
    ui:&mut Ui,value:&mut String,width:f32,enabled:bool,phone_number:bool
)->Response{
    let width=width.min(ui.available_width().max(1.0)).max(1.0);
    let edit=reception_recipient_text_edit(ui,value,width,false,phone_number);
    allocate_singleline_field(ui,Vec2::new(width,theme::INPUT_HEIGHT),edit,Some(enabled))
}

/// Place an inline editor in the same exact frame as Ui::place, while
/// retaining its native galley so the initial pointer position becomes a
/// real character cursor instead of forcing the end of the text.
fn reception_text_editor_at_click(
    ui:&mut Ui,cell:Rect,edit:egui::TextEdit<'_>,
    request_focus:bool,click_at:Option<egui::Pos2>
)->Response{
    let cell=crate::ui_layout::geometry::aligned_rect(cell);
    let mut placed=ui.new_child(
        egui::UiBuilder::new()
            .aligned_max_rect(cell)
            .layout(egui::Layout::centered_and_justified(
                egui::Direction::TopDown
            ))
    );
    let mut output=crate::highlight_native::fixed_text_edit_geometry(
        &mut placed,|placed|edit.show(placed));
    if request_focus{
        output.response.request_focus();
        // The product/amount editor can be inset a few points from the
        // clickable read-only cell. Clamp clicks in that border to the
        // nearest valid text position rather than falling back to the end.
        if let Some(pointer)=click_at.filter(|point|
            cell.expand2(egui::vec2(theme::SPACE_4,theme::SPACE_2))
                .contains(*point)
        ){
            let pointer=egui::pos2(
                pointer.x.clamp(cell.left(),cell.right()),
                pointer.y.clamp(cell.top(),cell.bottom())
            );
            // Galley coordinates honor Hangul widths, left/right align,
            // font choice, margins and horizontal text scrolling.
            let cursor=output.galley.cursor_from_pos(
                pointer-output.galley_pos
            );
            let range=egui::text::CCursorRange::one(cursor);
            output.state.cursor.set_char_range(Some(range));
            // The TextEditOutput still owns its state here. Capture the
            // newly resolved click caret BEFORE store consumes TextEditState.
            output.cursor_range=Some(range);
            crate::floating_notice::text_edit_caret(ui.ctx(),"reception.cell",&output);
            output.state.store(ui.ctx(),output.response.id);
            ui.ctx().request_repaint();
            return output.response;
        }
    }
    crate::floating_notice::text_edit_caret(ui.ctx(),"reception.cell",&output);
    output.response
}

/// Edit over the original 36pt input rectangle without shrinking it.
/// Ui::place never advances the parent layout cursor (Ui::put does).
/// The readonly control and focused control share the same builder, so the text
/// baseline, inset and phone font do not change when focus is acquired.
pub(crate) struct RecipientEditorState(crate::highlight::States);
impl From<bool> for RecipientEditorState{
    fn from(linked:bool)->Self{Self(crate::highlight::States{linked,..Default::default()})}
}
impl From<(bool,bool)> for RecipientEditorState{
    fn from((linked,required):(bool,bool))->Self{Self(crate::highlight::States{linked,required,..Default::default()})}
}
impl From<crate::highlight::States> for RecipientEditorState{
    fn from(states:crate::highlight::States)->Self{Self(states)}
}
pub(crate) fn reception_recipient_inline_cell_editor(
    ui:&mut Ui,cell:Rect,visible:Rect,value:&mut String,request_focus:bool,
    click_at:Option<egui::Pos2>,phone_number:bool,active:impl Into<RecipientEditorState>
)->Response{
    // The read response belongs to the original scroll child. The overlay
    // is rendered by its parent; retain its clip and full cell geometry.
    ui.with_restricted_shared_clip(visible.intersect(cell),|ui|{
        let RecipientEditorState(states)=active.into();
        let role=states.resolve();
        if let Some(role)=role{crate::highlight::field_background(ui,cell,role,true);}
        let before=phone_number.then(||value.clone());
        let before_cursor=if phone_number{separator_cursor_before_edit(ui)}else{None};
        let edit=reception_recipient_text_edit(ui,value,cell.width(),false,phone_number);
        let edit=if let Some(role)=role{
            let ink=crate::highlight::palette(role).ink.unwrap_or(theme::text_ink(theme::TextRole::Value,theme::TextState::Normal));
            edit.frame(false).text_color(ink)
        }else{edit};
        let response=reception_text_editor_at_click(ui,cell,edit,request_focus,click_at);
        if let Some(before)=before{normalize_phone_edit(ui,value,&before,before_cursor,&response);}
        if let Some(role)=role{crate::highlight::field_outline(ui,cell,role);}
        response
    })
}

/// Actual editor rendered IN the already allocated input cell; no dialog,
/// detached form, or second layout row. Focus and response are owned by egui.
pub(crate) fn reception_inline_cell_editor(
    ui:&mut Ui,cell:Rect,value:&mut String,request_focus:bool,
    click_at:Option<egui::Pos2>
)->Response{
    let rect=cell.shrink2(egui::vec2(theme::SPACE_4,theme::SPACE_2));
    let font=egui::FontId::proportional(typography::FONT_RECEPTION_ITEM_TEXT);
    let mut margin=typography::reception_cell_text_margin();
    // Keep the existing field inset, but anchor the first glyph at the
    // same cell + 8pt as the read-only product label.
    margin.left=theme::SPACE_4 as i8;
    margin.right=theme::SPACE_4 as i8;
    reception_text_editor_at_click(
        ui,rect,
        singleline_editor(value,font,rect.width(),Align::LEFT,margin),
        request_focus,click_at
    )
}

/// Money variant of the exact-rect editor: preserve the native caret,
/// table footprint and shared live separator/suffix behavior.
fn reception_money_inline_cell_editor(
    ui:&mut Ui,cell:Rect,value:&mut String,request_focus:bool,
    click_at:Option<egui::Pos2>,required:bool
)->Response{
    reception_money_editor_at_rect(
        ui,reception_item_amount_rect(cell),value,request_focus,click_at,
        (required.then_some(crate::highlight::Role::RequiredInput),true)
    )
}

fn reception_item_amount_rect(cell:Rect)->Rect{
    crate::ui_layout::geometry::aligned_rect(cell.shrink2(egui::vec2(0.0,theme::SPACE_2)))
}

fn reception_item_quantity_rect(cell:Rect)->Rect{
    crate::ui_layout::geometry::aligned_rect(cell.shrink2(egui::vec2(theme::SPACE_2,theme::SPACE_2)))
}

fn reception_item_quantity_unit_rect(inner:Rect,unit_width:f32)->Rect{
    let right=inner.right()-theme::FRAME_STROKE_WIDTH;
    Rect::from_min_max(egui::pos2(right-unit_width,inner.top()),
        egui::pos2(right,inner.bottom()))
}

/// Passive numbers and their permanent suffix use the native editor's
/// logical anchors. This never allocates a widget or touches the draft.
pub(crate) fn reception_item_numeric_text_slots(
    cell:Rect,kind:ReceptionNumericCell,unit_width:f32
)->(Rect,Rect){
    match kind{
        ReceptionNumericCell::Money=>{
            let rect=reception_item_amount_rect(cell);
            let inset=RECEPTION_ITEM_MONEY_UNIT_INSET;
            let right=rect.right()-inset;
            let number_right=rect.right()-f32::from(money_value_margin_width(unit_width,inset,0.0));
            (Rect::from_min_max(rect.min,egui::pos2(number_right,rect.bottom())),
             Rect::from_min_max(egui::pos2(right-unit_width,rect.top()),
                 egui::pos2(right,rect.bottom())))
        }
        ReceptionNumericCell::Quantity=>{
            let inner=reception_item_quantity_rect(cell).shrink(theme::FRAME_STROKE_WIDTH);
            let unit=reception_item_quantity_unit_rect(inner,unit_width);
            let number=crate::ui_layout::geometry::aligned_rect(Rect::from_min_max(
                egui::pos2(inner.left()+RECEPTION_QUANTITY_ARROW_WIDTH+theme::SPACE_2,inner.top()),
                egui::pos2(unit.left(),inner.bottom())));
            (number,unit)
        }
    }
}

fn reception_money_font()->egui::FontId{
    typography::data_value_font(
        typography::DataValueKind::Money,typography::DataValueContext::Reception
    )
}

fn reception_money_editor_at_rect(
    ui:&mut Ui,rect:Rect,value:&mut String,request_focus:bool,
    click_at:Option<egui::Pos2>,style:(Option<crate::highlight::Role>,bool)
)->Response{
    let (role,item)=style;
    // The preformatted draft is also the comparison baseline in both
    // callers. Normalize raw initial values for direct component reuse.
    if let Some(formatted)=formatted_money_input(value){*value=formatted;}
    let before=value.clone();
    // Freight retains its approved separate suffix. Item cells match
    // the compact table display without inserting a space on focus.
    let inset=if item{RECEPTION_ITEM_MONEY_UNIT_INSET}else{theme::SPACE_8};
    let gap=if item{0.0}else{RECEPTION_MONEY_UNIT_GAP};
    let (edit,unit_galley)=money_text_edit_with_unit(
        ui,value,reception_money_font(),rect.width(),"원",inset,
        gap,typography::reception_cell_text_margin(),false
    );
    if let Some(role)=role{crate::highlight::field_background(ui,rect,role,true);}
    let edit=if role.is_some(){edit.frame(false)}else{edit};
    let response=reception_text_editor_at_click(ui,rect,edit,request_focus,click_at);
    normalize_money_edit(ui,value,&before,&response);
    paint_money_unit(ui,response.rect,unit_galley,inset,false);
    if let Some(role)=role{crate::highlight::field_outline(ui,rect,role);}
    response
}

/// The unit occupies the former external label's width, keeping the
/// overall freight/COD group stable. Resting and focused money controls
/// use identical suffix geometry; only their interaction mode differs.
const RECEPTION_FREIGHT_MONEY_WIDTH:f32=104.0;

pub(crate) struct FreightAmountState{
    exempt:bool,role:Option<crate::highlight::Role>,editor_owns:bool,joined:bool,
}
impl From<bool> for FreightAmountState{
    fn from(exempt:bool)->Self{Self{exempt,role:None,editor_owns:false,joined:false}}
}
impl From<(bool,Option<crate::highlight::Role>,bool)> for FreightAmountState{
    fn from((exempt,role,editor_owns):(bool,Option<crate::highlight::Role>,bool))->Self{Self{exempt,role,editor_owns,joined:false}}
}
impl From<(bool,Option<crate::highlight::Role>,bool,bool)> for FreightAmountState{
    fn from((exempt,role,editor_owns,joined):(bool,Option<crate::highlight::Role>,bool,bool))->Self{
        Self{exempt,role,editor_owns,joined}
    }
}
pub(crate) fn reception_freight_money_readonly(ui:&mut Ui,value:&mut String,state:impl Into<FreightAmountState>)->Response{
    let FreightAmountState{exempt,role,editor_owns,joined}=state.into();
    let role=if editor_owns{None}else{role};
    // Match the adjoining payment selector, even when its slot is hidden.
    let size=Vec2::new(RECEPTION_FREIGHT_MONEY_WIDTH,theme::ACTION_STANDARD_HEIGHT);
    if let Some(role)=role{
        crate::highlight::field_background(ui,Rect::from_min_size(ui.cursor().min,size),role,true);
    }
    let frame=role.is_none()&&!editor_owns&&!joined;
    let response=if exempt{
        let mut label="면제".to_owned();
        let edit=singleline_editor(&mut label,reception_money_font(),
            RECEPTION_FREIGHT_MONEY_WIDTH,Align::Center,typography::reception_cell_text_margin());
        allocate_singleline_field(ui,size,edit.frame(frame).interactive(false),None)
    }else{
        let inset=theme::SPACE_8;
        let (edit,unit_galley)=money_text_edit_with_unit(
            ui,value,reception_money_font(),RECEPTION_FREIGHT_MONEY_WIDTH,
            "원",inset,RECEPTION_MONEY_UNIT_GAP,typography::reception_cell_text_margin(),false
        );
        let response=allocate_singleline_field(ui,size,edit.frame(frame).interactive(false),None);
        paint_money_unit(ui,response.rect,unit_galley,inset,false);
        response
    };
    if let Some(role)=role{crate::highlight::field_outline(ui,response.rect,role);}
    response
}

pub(crate) fn reception_freight_inline_cell_editor(
    ui:&mut Ui,cell:Rect,value:&mut String,request_focus:bool,
    click_at:Option<egui::Pos2>
)->Response{
    reception_money_editor_at_rect(ui,cell,value,request_focus,click_at,(None,false))
}
pub(crate) fn reception_freight_inline_cell_editor_emphasized(
    ui:&mut Ui,cell:Rect,value:&mut String,request_focus:bool,
    click_at:Option<egui::Pos2>,role:Option<crate::highlight::Role>
)->Response{
    reception_money_editor_at_rect(ui,cell,value,request_focus,click_at,(role,false))
}

/// Quantity uses the shared date-selector frame and segment buttons.
/// Only the numeric draft is editable; the fixed suffix never enters the
/// native quantity parser or changes when the cell gains focus.
const RECEPTION_QUANTITY_MAX:i64=9_007_199_254_740_991;
const RECEPTION_QUANTITY_ARROW_WIDTH:f32=16.0;

fn reception_quantity_step(value:&str,delta:i64)->Option<String>{
    let count=value.trim().replace(',',"").parse::<i64>().ok();
    match (count,delta){
        (Some(n),-1) if n>1 && n<=RECEPTION_QUANTITY_MAX=>Some((n-1).to_string()),
        (Some(n),1) if n>=0 && n<RECEPTION_QUANTITY_MAX=>Some((n+1).to_string()),
        (None,1) if value.trim().is_empty()=>Some("1".into()),
        _=>None,
    }
}

pub(crate) struct ReceptionQuantityEditorResponse{
    pub(crate) input:Response,
    pub(crate) step_interaction:bool,
}

fn reception_quantity_editor(
    ui:&mut Ui,cell:Rect,value:&mut String,request_focus:bool,
    click_at:Option<egui::Pos2>,maximum:i64,required:bool
)->ReceptionQuantityEditorResponse{
    let rect=reception_item_quantity_rect(cell);
    let mut placed=navigation_segment_child(
        ui,"reception-quantity-editor",rect,Layout::top_down(Align::Min)
    );
    let font=typography::data_value_font(
        typography::DataValueKind::Quantity,
        typography::DataValueContext::Reception
    );
    let decrease=reception_quantity_step(value,-1);
    let increase=reception_quantity_step(value,1)
        .filter(|next|next.parse::<i64>().is_ok_and(|n|n<=maximum));
    let (_, (input,step_interaction))=date_navigation_segmented_surface_with_state(
        &mut placed,"quantity-stepper",rect.size(),required.then_some(crate::highlight::Role::RequiredInput),|segments,inner|{
            // Left arrow pair; right-aligned value and permanent unit.
            let unit_ink=theme::text_ink(theme::TextRole::Value,theme::TextState::Normal);
            let unit=segments.painter().layout_no_wrap("개".into(),font.clone(),unit_ink);
            // Leave clearance for the rounded outer focus stroke.
            let arrow_rect=Rect::from_min_max(
                inner.min+egui::vec2(1.0,1.0),
                egui::pos2(inner.left()+RECEPTION_QUANTITY_ARROW_WIDTH,inner.bottom()-1.0)
            );
            let unit_rect=reception_item_quantity_unit_rect(inner,unit.size().x);
            let input_rect=Rect::from_min_max(
                egui::pos2(arrow_rect.right()+2.0,inner.top()),
                egui::pos2(unit_rect.left(),inner.bottom()));
            let mut input_ui=navigation_segment_child(
                segments,"quantity-value",input_rect,Layout::top_down(Align::Min)
            );
            let input=reception_text_editor_at_click(
                &mut input_ui,input_rect,
                singleline_editor(value,font.clone(),input_rect.width(),
                    Align::RIGHT,egui::Margin::ZERO).frame(false),
                request_focus,click_at
            );
            segments.painter().with_shared_clip(unit_rect).galley(
                egui::pos2(unit_rect.left(),unit_rect.center().y-unit.size().y/2.0),unit,unit_ink);

            let mut clicked=false;
            let half=arrow_rect.height()/2.0;
            for (index,next,up) in [
                (0,increase,true),
                (1,decrease,false),
            ]{
                let part=Rect::from_min_size(
                    egui::pos2(arrow_rect.left(),arrow_rect.top()+index as f32*half),
                    egui::vec2(arrow_rect.width(),half)
                );
                let mut button=navigation_segment_child(
                    segments,("quantity-arrow",index),part,Layout::left_to_right(Align::Center)
                );
                button.spacing_mut().item_spacing=Vec2::ZERO;
                // Do not let the standard button's minimum padding enlarge
                // the half-height arrow slots.
                button.spacing_mut().interact_size=Vec2::ZERO;
                button.spacing_mut().button_padding=Vec2::ZERO;
                let response=date_navigation_segment_button(
                    &mut button,arrow_rect.width(),next.is_some(),
                    DateNavigationSegmentGlyph::CompactVerticalChevron{up}
                );
                if response.clicked(){
                    if let Some(next)=next{*value=next;clicked=true;}
                }
            }
            let stroke=Stroke::new(theme::SOFT_DIVIDER_WIDTH,theme::border_ink(theme::BorderRole::Divider));
            segments.painter().line_segment(
                [arrow_rect.right_top(),arrow_rect.right_bottom()],stroke
            );
            segments.painter().line_segment(
                [egui::pos2(arrow_rect.left(),arrow_rect.center().y),
                 egui::pos2(arrow_rect.right(),arrow_rect.center().y)],stroke
            );
            // Pointer-down can remove TextEdit focus before the click is
            // released. Keep that draft alive until the arrow action resolves.
            let pressing=segments.input(|input|
                (input.pointer.any_down() || input.pointer.any_released())
                    && input.pointer.interact_pos().is_some_and(|p|arrow_rect.contains(p))
            );
            if clicked || pressing{input.request_focus();}
            (input,clicked||pressing)
        },
        |(input,step)|crate::highlight::States{required,focused:input.has_focus()||*step,..Default::default()}
    );
    ReceptionQuantityEditorResponse{input,step_interaction}
}

#[cfg(test)]
#[test]
fn reception_quantity_step_keeps_unit_out_of_native_draft_and_respects_bounds(){
    assert_eq!(reception_quantity_step("5",1).as_deref(),Some("6"));
    assert_eq!(reception_quantity_step("5",-1).as_deref(),Some("4"));
    assert_eq!(reception_quantity_step("",1).as_deref(),Some("1"));
    assert_eq!(reception_quantity_step("1",-1),None);
    assert_eq!(reception_quantity_step("5개",1),None);
    assert_eq!(reception_quantity_step(&RECEPTION_QUANTITY_MAX.to_string(),1),None);
}

/// Form wrapper for the same numeric stepper used by reception cells.
pub(crate) fn bounded_quantity_field(
    ui:&mut Ui,value:&mut String,enabled:bool,maximum:i64
){
    let previous=value.clone();
    ui.add_enabled_ui(enabled,|input|{
        let (rect,_)=input.shared_allocate_exact_size(
            Vec2::new(112.0,theme::INPUT_HEIGHT),egui::Sense::hover()
        );
        reception_quantity_editor(input,rect,value,false,None,maximum,false);
    });
    if !value.is_empty() && !value.parse::<i64>().is_ok_and(|n|(1..=maximum).contains(&n)){
        *value=previous;
    }
}

#[derive(Clone,Copy)]
pub(crate) enum ReceptionNumericCell{Quantity,Money}

/// A stepper click may temporarily move the text focus. Both consumers
/// must retain the draft until that click resolves.
pub(crate) fn reception_numeric_edit_finished(response:&Response,step_interaction:bool)->bool{
    crate::cell_navigation::worksheet_blur_finished(response,step_interaction)
}

pub(crate) struct NumericEditorState{kind:ReceptionNumericCell,required:bool}
impl From<ReceptionNumericCell> for NumericEditorState{
    fn from(kind:ReceptionNumericCell)->Self{Self{kind,required:false}}
}
impl From<(ReceptionNumericCell,bool)> for NumericEditorState{
    fn from((kind,required):(ReceptionNumericCell,bool))->Self{Self{kind,required}}
}
pub(crate) fn reception_item_numeric_editor(
    ui:&mut Ui,rect:Rect,value:&mut String,focus:bool,
    click_at:Option<egui::Pos2>,kind:impl Into<NumericEditorState>
)->(Response,bool){
    let NumericEditorState{kind,required}=kind.into();
    match kind{
        ReceptionNumericCell::Quantity=>{
            let editor=reception_quantity_editor(ui,rect,value,focus,click_at,RECEPTION_QUANTITY_MAX,required);
            (editor.input,editor.step_interaction)
        }
        ReceptionNumericCell::Money=>(
            reception_money_inline_cell_editor(ui,rect,value,focus,click_at,required),false
        )
    }
}

// Shared controls and presentation profiles.
/// Read-only TextEdit does not reliably own the egui hover response.
/// One shared hit target now owns field hover, I-beam cursor and inline-click
/// handoff for both recipient details and read-only workflow views.
pub(crate) fn reception_recipient_value_hit(ui:&mut Ui,display:&Response)->Response{
    let hit=ui.interact(
        display.rect,
        display.id.with("recipient-value-hit"),
        egui::Sense::click()
    );
    #[cfg(test)]
    crate::ui_test_support::record_highlight_target("recipient field hit",hit.rect,ui.clip_rect());
    #[cfg(test)]
    crate::ui_test_support::record_control_response("recipient field hit",&hit,ui.clip_rect(),None);
    if hit.hovered(){
        ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
    }
    hit
}

/// OCR image zoom uses a fixed control width and a separate formatted label.
/// Keep the native slider's keyboard and drag behavior.
pub(crate) fn ocr_zoom_slider(ui:&mut Ui,zoom:&mut f32)->Response{
    let response=ui.shared_add_sized(
        Vec2::new(118.0,24.0),
        egui::Slider::new(zoom,0.5..=4.0).show_value(false)
    );
    #[cfg(test)]
    crate::ui_test_support::record_highlight_target("OCR slider",response.rect,ui.clip_rect());
    #[cfg(test)]
    crate::ui_test_support::record_control_response("OCR slider",&response,ui.clip_rect(),None);
    response
}

#[cfg(test)]
mod regression_tests;
