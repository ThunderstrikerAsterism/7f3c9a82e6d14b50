//! Shared selection triggers, option rows and searchable menus; overlay owns popup lifetime.
use crate::ui_layout::geometry::SharedPainterClipExt as _;
use crate::ui_layout::geometry::SharedAllocationExt as _;
use eframe::egui::{self,Color32,Rect,Response,Stroke,Ui,Vec2};
use crate::ui_layout::geometry::UiWidthPolicyExt;
use crate::{theme,typography};
use crate::input::management_search_field;
use crate::theme::{text_ink,TextRole,TextState};

const MANAGEMENT_DROPDOWN_MENU_MAX_HEIGHT: f32 = 320.0;
const MANAGEMENT_SEARCHABLE_POPUP_MIN_WIDTH: f32 = 280.0;
const MANAGEMENT_DROPDOWN_OPTION_HEIGHT: f32 = 28.0;

fn trigger_height(ui: &Ui) -> f32 {
    theme::ACTION_STANDARD_HEIGHT.max(ui.spacing().interact_size.y)
}

const TRIGGER_ARROW_WIDTH:f32=30.0;
const TRIGGER_CAPTION_INSET:f32=theme::SPACE_8;

fn caption_top(rect:Rect,galley:&egui::Galley)->f32{
    rect.top()+typography::management_dropdown_option_text_y(rect.height(),galley)
}

/// Reserve fixed labels using the same font and chrome as the trigger.
pub(crate) fn caption_trigger_width(ui:&Ui,labels:&[&str],minimum:f32)->f32{
    labels.iter().map(|label|{
        let galley=typography::management_control_text_galley(ui,label,Color32::PLACEHOLDER);
        galley.size().x.max(galley.mesh_bounds.right())
            +2.0*TRIGGER_CAPTION_INSET+TRIGGER_ARROW_WIDTH+theme::FRAME_STROKE_WIDTH
    }).fold(minimum,f32::max).ceil()
}

/// Sentence fragments share the adjacent dropdown's font, line box and baseline.
/// The sentence owns composition; the existing dropdown still owns interaction.
#[derive(Clone,Copy)]
pub(crate) enum SentencePrefix<'a>{Plain(&'a str),Question(&'a str)}
impl<'a> From<&'a str> for SentencePrefix<'a>{
    fn from(text:&'a str)->Self{Self::Plain(text)}
}
impl<'a> SentencePrefix<'a>{
    pub(crate) fn text(self)->&'a str{match self{Self::Plain(text)|Self::Question(text)=>text}}
    pub(crate) fn galley(self,ui:&Ui,ink:Color32)->std::sync::Arc<egui::Galley>{
        match self{
            Self::Plain(text)=>typography::management_control_text_galley(ui,text,ink),
            Self::Question(text)=>typography::management_question_text_galley(ui,text,ink),
        }
    }
}
pub(crate) fn management_sentence_text<'a>(ui:&mut Ui,prefix:impl Into<SentencePrefix<'a>>){
    let prefix=prefix.into();
    let text=prefix.text();
    let state = if ui.is_enabled() { TextState::Normal } else { TextState::Disabled };
    let ink = text_ink(TextRole::Value,state);
    let galley=prefix.galley(ui,ink);
    let (rect,response) = ui.shared_allocate_exact_size(Vec2::new(galley.size().x,trigger_height(ui)),egui::Sense::hover());
    response.widget_info(||egui::WidgetInfo::labeled(egui::WidgetType::Label,ui.is_enabled(),text));
    ui.painter().galley(egui::pos2(rect.left(),caption_top(rect,&galley)),galley,ink);
}

/// Caption state is supplied by the selection owner, not inferred from text.
#[derive(Clone,Copy)]
pub(crate) struct DropdownCaption<'a>{
    label:&'a str,
    placeholder:bool,
}
impl<'a> DropdownCaption<'a>{
    pub(crate) fn new(label:&'a str,placeholder:bool)->Self{Self{label,placeholder}}
}
impl<'a> From<&'a str> for DropdownCaption<'a>{
    fn from(label:&'a str)->Self{Self::new(label,false)}
}
impl<'a> From<&'a String> for DropdownCaption<'a>{
    fn from(label:&'a String)->Self{Self::new(label.as_str(),false)}
}
use crate::scrollbar::{scroll_area,ScrollAxes};
use crate::ui_primitives::{management_body_state_inline,overflow_tooltip,ManagementChevronDirection,paint_management_chevron_with_color};

/// Configure the shared SINGLE-SELECT popup only. Never recolor
/// unrelated checkboxes, tables, global widget hover, or order selection.
fn management_dropdown_option_palette(ui:&mut Ui){
    crate::highlight::dropdown_options(ui);
}

/// Reference "접수일 기준" dropdown: 34pt dark trigger, separated
/// right-hand chevron, 1pt outline, 6pt corner radius. This replaces native
/// ComboBox triggers where management screens need the same visual language.
/// The caller retains its existing option values and change handling.
pub(crate) fn management_dropdown<'a>(
    ui:&mut Ui,label:impl Into<DropdownCaption<'a>>,width:f32,enabled:bool,
    options:impl FnOnce(&mut Ui)
)->Response {
    let label=label.into();
    management_dropdown_inner(ui,label.label,label.label,width,enabled,false,None,None,label.placeholder,(None,false),options)
}
/// A review accent changes the shared trigger's persistent surface only.
pub(crate) fn management_dropdown_with_emphasis(
    ui:&mut Ui,label:&str,width:f32,enabled:bool,emphasis:Option<crate::highlight::Role>,
    options:impl FnOnce(&mut Ui),
)->Response{
    ui.scope(|ui|{
        // Keep the selected review cue visible even when this menu is read-only.
        if emphasis.is_some(){ui.visuals_mut().disabled_alpha=1.0;}
        management_dropdown_inner(ui,label,label,width,enabled,false,None,None,false,(emphasis,false),options)
    }).inner
}
/// Same management dropdown master, with an optional colored status mark.
/// This only changes the glyph painting; popup placement, hover and row
/// selection remain owned by the shared management dropdown.
pub(crate) fn management_status_dropdown(
    ui:&mut Ui,label:&str,width:f32,enabled:bool,
    status_color:Color32,options:impl FnOnce(&mut Ui)
)->Response {
    management_dropdown_inner(
        ui,label,label,width,enabled,false,Some(status_color),None,false,(None,false),options
    )
}

/// Compact, two-option menus such as 선불 / 착불 never grow wider than their
/// own trigger. Other selectors may expand to fit longer catalog names.
#[cfg(test)]
pub(crate) fn management_dropdown_compact(
    ui:&mut Ui,label:&str,width:f32,enabled:bool,
    options:impl FnOnce(&mut Ui)
)->Response {
    management_dropdown_inner(ui,label,label,width,enabled,true,None,None,false,(None,false),options)
}

/// A mixed label keeps the common trigger, menu, selection and overflow
/// behavior. Callers supply semantic value spans, never a local painter.
pub(crate) fn management_dropdown_values(
    ui:&mut Ui,label:&egui::text::LayoutJob,width:f32,enabled:bool,placeholder:bool,
    options:impl FnOnce(&mut Ui)
)->Response{
    management_dropdown_inner(ui,&label.text,&label.text,width,enabled,false,None,Some(label),placeholder,(None,false),options)
}

/// Shared 34pt management trigger; the hierarchical category popup and
/// ordinary selectors must use the SAME paint, chevron and hover geometry.
pub(crate) fn management_dropdown_trigger<'a>(
    ui:&mut Ui,label:impl Into<DropdownCaption<'a>>,width:f32,enabled:bool,
    indicator:Option<Color32>,
)->Response {
    let label=label.into();
    management_dropdown_trigger_full_label(ui,label.label,label.label,width,enabled,indicator,label.placeholder)
}

pub(crate) fn management_dropdown_trigger_full_label(
    ui:&mut Ui,label:&str,full_label:&str,width:f32,enabled:bool,
    indicator:Option<Color32>,placeholder:bool,
)->Response {
    management_dropdown_trigger_inner(ui,label,full_label,width,enabled,indicator,None,placeholder,(None,false))
}

fn management_dropdown_trigger_inner(
    ui:&mut Ui,label:&str,full_label:&str,width:f32,enabled:bool,
    indicator:Option<Color32>,values:Option<&egui::text::LayoutJob>,placeholder:bool,chrome:(Option<crate::highlight::Role>,bool),
)->Response {
    // Keep exact toolbar/cell width without stretching the subsequent action
    // or exceeding a narrow selector slot.
    let width=width.min(ui.available_width()).max(1.0);
    // Parent Ui may be disabled independently of the explicit enabled flag.
    let interactive=enabled && ui.is_enabled();
    let (emphasis,joined)=chrome;
    let (fill,_,stroke)=crate::button::field_action_palette(interactive,theme::text_ink(theme::TextRole::Value,theme::TextState::Normal));
    let stroke=if joined{Stroke::NONE}else{stroke};
    let mut corners=crate::highlight::Geometry::Control.corners();
    if joined{corners.nw=0;corners.sw=0;}
    let arrow_ink=theme::icon_ink(theme::IconRole::Secondary,theme::VisualState::enabled(interactive));
    // Inline modal rows opt into the 36pt form interaction height;
    // standard management toolbars retain their 34pt minimum.
    let height=trigger_height(ui);
    let trigger=ui.scope(|ui|{
        // The invisible native caption and its padding must not enlarge
        // the control beyond the row chosen by the caller.
        let mut button=egui::Button::new("")
            .small()
            .min_size(Vec2::new(width,height))
            .corner_radius(corners);
        if interactive{
            crate::highlight::action_widget(ui,fill,stroke,(false,emphasis));
        }else{
            let (fill,stroke)=crate::highlight::persistent_surface(fill,stroke,emphasis);
            button=button.fill(fill).stroke(stroke);
        }
        ui.add_enabled(enabled,button)
    }).inner;
    let rect=trigger.rect;
    #[cfg(test)]
    crate::ui_test_support::record_control_response("dropdown",&trigger,ui.clip_rect(),Some(height));
    let painter=ui.painter().with_shared_clip(rect);
    let arrow_left=rect.right()-TRIGGER_ARROW_WIDTH;
    let caption_ink=if placeholder{text_ink(TextRole::Value,TextState::Placeholder)}
        else if interactive{indicator.unwrap_or(text_ink(TextRole::Value,TextState::Normal))}
        else{text_ink(TextRole::Value,TextState::Disabled)};
    let caption=if let Some(values)=values{
        ui.fonts_mut(|fonts|fonts.layout_job(typography::dropdown_value_job(values,caption_ink)))
    }else{
        typography::management_control_text_galley(ui,label,caption_ink)
    };
    // Sales status selectors sit in a narrow price column. Reserve the
    // indicator without clipping the longest label ("판매준비중").
    let caption_x=rect.left()+if indicator.is_some(){
        theme::SPACE_24
    }else{TRIGGER_CAPTION_INSET};
    let text_clip=Rect::from_min_max(
        egui::pos2(caption_x,rect.top()+theme::SPACE_2),
        egui::pos2((arrow_left-TRIGGER_CAPTION_INSET).max(caption_x),rect.bottom()-theme::SPACE_2)
    );
    if let Some(color)=indicator{
        painter.circle_filled(
            egui::pos2(rect.left()+theme::SPACE_12,rect.center().y),
            3.5,color
        );
    }
    let overflow=caption.size().x.max(caption.mesh_bounds.right())>text_clip.width();
    if text_clip.is_positive(){
        let caption=if overflow{
            let mut job=(*caption.job).clone();
            // Preserve mixed font spans and allow ellipsis, not cut glyphs.
            job.wrap.max_width=(text_clip.width()-theme::FRAME_STROKE_WIDTH).max(0.0);
            job.wrap.max_rows=1;
            job.wrap.break_anywhere=true;
            ui.fonts_mut(|fonts|fonts.layout_job(job))
        }else{caption};
        if text_clip.width()>=caption.mesh_bounds.right(){
            painter.with_shared_clip(text_clip).galley(
                egui::pos2(caption_x,caption_top(rect,&caption)),caption,caption_ink
            );
        }
    }
    if !joined{painter.line_segment(
        [egui::pos2(arrow_left,rect.top()+5.0),
         egui::pos2(arrow_left,rect.bottom()-5.0)],
        Stroke::new(theme::SOFT_DIVIDER_WIDTH,theme::border_ink(theme::BorderRole::Divider))
    );}
    // Restore the pre-enlargement dropdown chevron dimensions; the date
    // prev/next controls rotate this same shared shape.
    paint_management_chevron_with_color(
        &painter,egui::pos2(rect.right()-TRIGGER_ARROW_WIDTH*0.5,rect.center().y),
        ManagementChevronDirection::Down,arrow_ink
    );
    if interactive {
        crate::floating_notice::remember_response(ui.ctx(),&trigger);
    }
    overflow_tooltip(trigger,overflow||label!=full_label,full_label)
}

/// Common vertical spacing for normal and searchable dropdown menus.
fn configure_option_menu(ui:&mut Ui){
    management_dropdown_option_palette(ui);
    ui.spacing_mut().item_spacing.y=theme::SPACE_4;
}
fn configure_option_rows(ui:&mut Ui){
    ui.spacing_mut().item_spacing.y=theme::SPACE_4;
    ui.spacing_mut().interact_size.y=MANAGEMENT_DROPDOWN_OPTION_HEIGHT;
}

fn management_dropdown_inner(
    ui:&mut Ui,label:&str,full_label:&str,width:f32,enabled:bool,
    compact:bool,indicator:Option<Color32>,values:Option<&egui::text::LayoutJob>,placeholder:bool,chrome:(Option<crate::highlight::Role>,bool),
    options:impl FnOnce(&mut Ui)
)->Response {
    let width=width.min(ui.available_width()).max(1.0);
    let trigger=management_dropdown_trigger_inner(
        ui,label,full_label,width,enabled,indicator,values,placeholder,chrome
    );
    crate::overlay::show_menu(&trigger,None,|menu|{
            // Every selectable row reports its parent trigger, never its
            // popup-row pointer, to the shared action-notice origin.
            menu.apply_shared_width(crate::ui_layout::geometry::CardWidthPolicy::FillAvailable,width);
            if compact {menu.apply_shared_width(crate::ui_layout::geometry::CardWidthPolicy::UpperLimit,width);}
            configure_option_menu(menu);
            // The popup frame owns its 4pt inset. Use full-height selectable
            // rows, so Hangul glyph ink has space above AND below its center.
            // Horizontal auto-shrink is mandatory: forcing a wide ScrollArea
            // caused 90pt 선불/착불 selectors to open ~600pt-wide menus.
            let scroll=scroll_area(ScrollAxes::Vertical)
                .max_height(MANAGEMENT_DROPDOWN_MENU_MAX_HEIGHT)
                .auto_shrink([true,true]);
            let scroll=if compact {scroll.max_width(width)}else{scroll};
            scroll.show(menu,|choices|{
                configure_option_rows(choices);
                if compact{choices.apply_shared_width(crate::ui_layout::geometry::CardWidthPolicy::Fixed,width);}
                options(choices);
            });
        });
    trigger
}

/// One search-capable choice for a management single-select dropdown.
/// Its stable ID is the value passed to the existing catalog/filter workflow;
/// search_text can additionally contain localized names and registry aliases.
#[derive(Clone,Debug,PartialEq,Eq)]
pub(crate) struct ManagementSearchChoice {
    pub(crate) value:String,
    pub(crate) label:String,
    pub(crate) search_text:String,
}
impl ManagementSearchChoice {
    pub(crate) fn new(value:String,label:String,search_text:String)->Self{
        Self{value,label,search_text}
    }
}

fn management_search_choice_matches(
    choice:&ManagementSearchChoice,query:&str
)->bool{
    let query=query.trim().to_lowercase();
    query.is_empty()
        ||choice.label.to_lowercase().contains(&query)
        ||choice.search_text.to_lowercase().contains(&query)
}

/// A searchable variant of the existing single-select master. The trigger,
/// palette, selection semantics, 28pt option rows, click-to-close and toast
/// anchor all remain shared; only a 36pt search field is added above the
/// internally scrolling choices. Search never changes the selected value.
pub(crate) fn management_searchable_dropdown<'a>(
    ui:&mut Ui,label:impl Into<DropdownCaption<'a>>,width:f32,enabled:bool,
    current:&mut String,options:&[ManagementSearchChoice],hint:&str,
)->Response{
    let trigger=management_dropdown_trigger(ui,label,width,enabled,None);
    let id=trigger.id.with("management-searchable-dropdown");
    let ctx=ui.ctx().clone();
    let mut search=ctx.data_mut(|data|
        data.get_temp::<String>(id).unwrap_or_default()
    );
    if trigger.clicked(){search.clear();}
    // The search field needs room even on a 148pt toolbar trigger, but
    // long brand names must never stretch the popup or surrounding toolbar.
    let popup_width=width.max(MANAGEMENT_SEARCHABLE_POPUP_MIN_WIDTH)
        .min((ctx.content_rect().width()-theme::SPACE_24).max(1.0));
    crate::overlay::show_menu(&trigger,None,|menu|{
            menu.apply_shared_width(crate::ui_layout::geometry::CardWidthPolicy::Bounded,popup_width);
            configure_option_menu(menu);
            let input_width=menu.available_width().max(1.0);
            management_search_field(menu,&mut search,input_width,hint);
            let visible=options.iter()
                .filter(|choice|management_search_choice_matches(choice,&search))
                .collect::<Vec<_>>();
            scroll_area(ScrollAxes::Vertical)
                .id_salt("management-searchable-options")
                .max_height(MANAGEMENT_DROPDOWN_MENU_MAX_HEIGHT)
                .auto_shrink([false,true])
                .show(menu,|list|{
                    configure_option_rows(list);
                    if visible.is_empty(){
                        management_body_state_inline(list,"검색 결과가 없습니다.");
                    }else{
                        for choice in visible{
                            management_dropdown_option(
                                list,current,choice.value.clone(),&choice.label
                            );
                        }
                    }
                });
        });
    ctx.data_mut(|data|data.insert_temp(id,search));
    trigger
}

/// Navigation belongs to the focused editor, not to the committed value.
#[derive(Clone,Default)]
struct InputSuggestionState{
    popup:Option<egui::Id>,
    active:Option<usize>,
    query:String,
    composing:bool,
}

/// Consume only this editor's navigation keys before native TextEdit.
/// A composition/commit pass is left to the native IME.
pub(crate) fn management_input_suggestions(
    ui:&mut Ui,current:&mut String,width:f32,registry_margin:Option<egui::Margin>,
    choices:impl Fn(&str)->Vec<&'static str>,
)->Response{
    let editor_id=ui.next_auto_id().with("management-input-suggestion-editor");
    let state_id=editor_id.with("suggestion-state");
    let ctx=ui.ctx().clone();
    let mut state=ctx.data(|d|d.get_temp::<InputSuggestionState>(state_id).unwrap_or_default());
    let focused=ui.is_enabled()&&ctx.memory(|m|m.has_focus(editor_id)&&m.allows_interaction(ui.layer_id()));
    let open=state.popup.is_some_and(|id|crate::overlay::input_menu_open(&ctx,id));
    if !open||state.query!=*current{state.active=None;}
    let previous=if focused&&open{choices(current)}else{Vec::new()};
    let mut accept=None;
    let mut dismiss=false;
    let (composing,ime_guard)=crate::input::suggestion_ime_state(&ctx,focused,state.composing);
    state.composing=composing;
    // Tab remains native focus traversal, never an implicit selection.
    if open&&ctx.input(|i|i.key_pressed(egui::Key::Tab)){dismiss=true;}
    if focused&&open&&!dismiss&&!ime_guard&&!previous.is_empty(){
        ctx.input_mut(|i|{
            // Do not confirm a stale candidate on the same pass as editing.
            if i.events.iter().any(|e|matches!(e,egui::Event::Text(_)|egui::Event::Paste(_)|egui::Event::Cut|egui::Event::Ime(_))){return;}
            i.events.retain(|event|{
                let egui::Event::Key{key,pressed:true,modifiers,..}=event else{return true;};
                if *modifiers!=egui::Modifiers::NONE{return true;}
                if accept.is_some()||dismiss{return !matches!(key,egui::Key::ArrowUp|egui::Key::ArrowDown|egui::Key::Enter|egui::Key::Escape);}
                match key{
                    egui::Key::ArrowDown=>{
                        state.active=Some(state.active.map_or(0,|n|(n+1).min(previous.len()-1)));
                        false
                    }
                    egui::Key::ArrowUp=>{
                        state.active=Some(state.active.map_or(previous.len()-1,|n|n.saturating_sub(1)));
                        false
                    }
                    egui::Key::Enter if state.active.is_some()=>{
                        accept=state.active.filter(|&n|n<previous.len());
                        false
                    }
                    egui::Key::Escape=>{dismiss=true;false}
                    _=>true,
                }
            });
        });
    }
    if dismiss{
        if let Some(id)=state.popup{crate::overlay::dismiss_input_menu(&ctx,id);}
        state.active=None;
    }
    let mut owner=crate::input::suggestion_text_field(ui,current,width,registry_margin,editor_id,ime_guard);
    let options=choices(current);
    if owner.changed()||state.query!=*current||state.active.is_some_and(|n|n>=options.len()){
        state.active=None;
        accept=None;
    }
    let before=current.clone();
    let mut chosen=false;
    if !dismiss{
        let width=owner.rect.width().max(220.0).min((ctx.content_rect().width()-theme::SPACE_24).max(1.0));
        crate::overlay::show_input_menu(&owner,!options.is_empty(),|menu|{
            menu.apply_shared_width(crate::ui_layout::geometry::CardWidthPolicy::Bounded,width);
            configure_option_menu(menu);
            let height=(7.0*(MANAGEMENT_DROPDOWN_OPTION_HEIGHT+theme::SPACE_4))
                .min(MANAGEMENT_DROPDOWN_MENU_MAX_HEIGHT);
            crate::scrollbar::fixed_result_viewport(menu,"management-input-suggestions",height,|list|{
                configure_option_rows(list);
                let row_width=list.available_width().max(1.0);
                for (index,&name) in options.iter().enumerate(){
                    let row=management_dropdown_option_inner(list,current,name.to_owned(),name,
                        ManagementDropdownOptionStyle::FullWidth(row_width,state.active==Some(index)),None);
                    if row.clicked(){chosen=true;}
                }
                if !chosen{
                    if let Some(name)=accept.and_then(|index|options.get(index)){
                        *current=(*name).to_owned();
                        chosen=true;
                        crate::floating_notice::dropdown_option_selected(list.ctx());
                        list.close();
                    }
                }
            });
        });
    }
    let popup_id=crate::overlay::input_menu_id(&owner);
    if chosen{
        crate::overlay::dismiss_input_menu(&ctx,popup_id);
        owner.request_focus();
        if let Some(mut editor)=egui::TextEdit::load_state(&ctx,owner.id){
            let end=egui::text::CCursor::new(current.chars().count());
            editor.cursor.set_char_range(Some(egui::text::CCursorRange::one(end)));
            editor.store(&ctx,owner.id);
        }
        state.active=None;
        state.composing=false;
        ctx.request_repaint();
    }else if owner.lost_focus()||!owner.enabled(){
        crate::overlay::dismiss_input_menu(&ctx,popup_id);
        state.active=None;
        state.composing=false;
    }
    if *current!=before{owner.mark_changed();}
    let open_now=crate::overlay::input_menu_open(&ctx,popup_id);
    state.popup=open_now.then_some(popup_id);
    if !open_now{state.active=None;}
    if owner.has_focus(){
        // egui 0.33.3 TextEdit sets its default focus filter while drawing.
        // Override it for the following pass only while this menu owns Esc.
        ctx.memory_mut(|m|m.set_focus_lock_filter(owner.id,egui::EventFilter{
            horizontal_arrows:true,vertical_arrows:true,tab:false,escape:open_now||state.composing
        }));
    }
    state.query=current.clone();
    ctx.data_mut(|d|d.insert_temp(state_id,state));
    owner
}

/// All menu options share native selection, optical text alignment and
/// notification/close behavior. Compact rows retain exact-width allocation;
/// status rows retain their indicator dot and label inset.
#[derive(Clone,Copy)]
enum ManagementDropdownOptionStyle {
    Standard,
    Status(Color32),
    FullWidth(f32,bool),
    Compact(f32),
}

fn management_dropdown_option_inner<T:PartialEq>(
    ui:&mut Ui,current:&mut T,value:T,label:&str,
    style:ManagementDropdownOptionStyle,values:Option<&egui::text::LayoutJob>
)->Response{
    // Invisible native label reserves the same semantic glyph widths as
    // the visible label while preserving native selection and keyboard input.
    let invisible:egui::WidgetText=if let Some(values)=values{
        typography::dropdown_value_job(values,Color32::TRANSPARENT).into()
    }else{
        typography::management_control_text_galley(ui,label,Color32::TRANSPARENT).into()
    };
    let selected=*current==value||matches!(style,ManagementDropdownOptionStyle::FullWidth(_,true));
    let response=match style{
        ManagementDropdownOptionStyle::FullWidth(width,_)|ManagementDropdownOptionStyle::Compact(width)=>{
            let mut response=ui.shared_add_sized(
                Vec2::new(width,MANAGEMENT_DROPDOWN_OPTION_HEIGHT),
                egui::Button::selectable(selected,invisible)
            );
            if response.clicked() && *current!=value{
                *current=value;
                response.mark_changed();
            }
            response
        }
        _=>ui.selectable_value(current,value,invisible),
    };
    let row=response.rect;
    let painter=ui.painter().with_shared_clip(row.shrink(2.0));
    #[cfg(test)]
    {
        crate::ui_test_support::record_highlight_target("dropdown option",row,ui.clip_rect());
        crate::ui_test_support::record_control_response("dropdown option",&response,ui.clip_rect(),None);
    }
    let caption_ink=match style{
        ManagementDropdownOptionStyle::Status(color)=>color,
        _ if selected=>theme::selected_palette().text,
        _=>theme::text_ink(theme::TextRole::Value,theme::TextState::Normal),
    };
    let galley=if let Some(values)=values{
        ui.fonts_mut(|fonts|fonts.layout_job(typography::dropdown_value_job(values,caption_ink)))
    }else{
        typography::management_control_text_galley(ui,label,caption_ink)
    };
    let x=match style{
        ManagementDropdownOptionStyle::Standard|ManagementDropdownOptionStyle::FullWidth(_,_)=>row.left()+theme::SPACE_8,
        ManagementDropdownOptionStyle::Compact(_)=>row.center().x-galley.size().x*0.5,
        ManagementDropdownOptionStyle::Status(color)=>{
            painter.circle_filled(
                egui::pos2(row.left()+theme::SPACE_12,row.center().y),4.0,color
            );
            row.left()+theme::SPACE_24
        }
    };
    painter.galley(
        egui::pos2(
            x,row.top()+typography::management_dropdown_option_text_y(
                row.height(),&galley
            ),
        ),
        galley,caption_ink,
    );
    if response.clicked(){
        crate::floating_notice::dropdown_option_selected(ui.ctx());
        ui.close();
    }
    response
}

pub(crate) fn management_dropdown_option<T:PartialEq>(
    ui:&mut Ui,current:&mut T,value:T,label:&str
)->Response {
    management_dropdown_option_inner(ui,current,value,label,
        ManagementDropdownOptionStyle::Standard,None)
}

pub(crate) fn management_dropdown_option_values<T:PartialEq>(
    ui:&mut Ui,current:&mut T,value:T,label:&egui::text::LayoutJob
)->Response{
    management_dropdown_option_inner(ui,current,value,&label.text,
        ManagementDropdownOptionStyle::Standard,Some(label))
}

pub(crate) fn management_status_dropdown_option<T:PartialEq>(
    ui:&mut Ui,current:&mut T,value:T,label:&str,color:Color32
)->Response {
    management_dropdown_option_inner(ui,current,value,label,
        ManagementDropdownOptionStyle::Status(color),None)
}

pub(crate) fn management_dropdown_compact_option<T:PartialEq>(
    ui:&mut Ui,current:&mut T,value:T,label:&str,width:f32
)->Response {
    management_dropdown_option_inner(ui,current,value,label,
        ManagementDropdownOptionStyle::Compact(width),None)
}


// Shared controls and presentation profiles.
/// Do not swap the COD selector for a textual caption during a Rust save.
/// The shared dropdown keeps its width, baseline, outline and chevron in
/// BOTH states; only hit-testing is disabled while another edit is pending.
pub(crate) struct CodState{editable:bool,review:bool,joined:bool}
impl From<bool> for CodState{
    fn from(editable:bool)->Self{Self{editable,review:false,joined:false}}
}
impl From<(bool,bool)> for CodState{
    fn from((editable,review):(bool,bool))->Self{Self{editable,review,joined:false}}
}
impl From<(bool,bool,bool)> for CodState{
    fn from((editable,review,joined):(bool,bool,bool))->Self{Self{editable,review,joined}}
}
pub(crate) fn reception_cod_dropdown(
    ui:&mut Ui,collect:Option<bool>,state:impl Into<CodState>
)->(bool,Response){
    let CodState{editable,review,joined}=state.into();
    let mut selected=collect.unwrap_or(false);
    let label=match collect {
        Some(true)=>"착불",
        Some(false)=>"선불",
        None if editable=>"선불",
        None=>"—",
    };
    let response=management_dropdown_inner(ui,label,label,90.0,editable,true,None,None,false,
        (crate::highlight::freight_role(false,review),joined),|menu|{
        management_dropdown_compact_option(menu,&mut selected,false,"선불",90.0);
        management_dropdown_compact_option(menu,&mut selected,true,"착불",90.0);
    });
    (editable && selected!=collect.unwrap_or(false),response)
}

#[cfg(test)]
mod regression_tests;
