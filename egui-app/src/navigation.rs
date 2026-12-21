//! Shared date selection, segmented navigation and recipient/count traversal.
use crate::ui_layout::geometry::SharedAllocationExt as _;
use crate::ui_layout::geometry::SharedPainterClipExt as _;
use crate::ui_layout::geometry::AlignedUiBuilderExt as _;
use chrono::{Datelike,Duration as Days,Months,NaiveDate};
use crate::ui_layout::geometry::UiWidthPolicyExt;
use eframe::egui::{self,Align,Color32,Layout,Rect,Response,Sense,Stroke,Ui,Vec2};
#[cfg(test)]
use eframe::egui::UiBuilder;
use crate::{theme,typography};
use crate::ui_primitives::{date_navigation_segmented_surface,navigation_segment_child,ManagementChevronDirection,overflow_tooltip};
use crate::button::{date_navigation_segment_button,DateNavigationSegmentGlyph};
use crate::input::management_date_text_field_impl;

// Private calendar geometry; shared date arrow width remains canonical.
const CALENDAR_DAY_WIDTH: f32 = 72.0;
const CALENDAR_DAY_HEIGHT: f32 = 70.0;
const CALENDAR_GRID_GAP: f32 = 2.0;
const CALENDAR_GRID_WIDTH: f32 = 7.0*CALENDAR_DAY_WIDTH+6.0*CALENDAR_GRID_GAP;
#[cfg(test)]
use crate::{ui_test_support::test_context,ui_primitives::form_field_label};

/// Clamp the selected recipient and expose navigation availability separately
/// from header visibility. A single recipient still has a visible 1/1 header;
/// only its previous/next controls are disabled.
fn reception_recipient_navigation_state(
    index:usize,total:usize,navigation_enabled:bool
)->Option<(usize,bool,bool)>{
    if total==0{return None;}
    let current=index.min(total-1);
    Some((
        current,
        navigation_enabled && current>0,
        navigation_enabled && current+1<total
    ))
}

#[cfg(test)]
mod reception_recipient_navigation_state_tests{
    use super::*;

    #[test]
    fn one_recipient_keeps_name_and_progress_with_both_arrows_disabled(){
        assert_eq!(
            reception_recipient_navigation_state(0,1,true),
            Some((0,false,false))
        );
    }

    #[test]
    fn multiple_recipients_enable_only_the_available_direction(){
        assert_eq!(
            reception_recipient_navigation_state(0,2,true),
            Some((0,false,true))
        );
        assert_eq!(
            reception_recipient_navigation_state(1,2,true),
            Some((1,true,false))
        );
    }

    #[test]
    fn busy_or_pending_work_disables_only_the_arrows(){
        assert_eq!(
            reception_recipient_navigation_state(0,1,false),
            Some((0,false,false))
        );
        assert_eq!(
            reception_recipient_navigation_state(0,3,false),
            Some((0,false,false))
        );
        assert_eq!(
            reception_recipient_navigation_state(1,3,false),
            Some((1,false,false))
        );
    }

    #[test]
    fn empty_recipient_list_has_no_navigator(){
        assert_eq!(reception_recipient_navigation_state(0,0,true),None);
    }
}

/// Navigate one recipient from the 34pt section HEADER. The name and 1/N
/// progress remain visible for one shipment and while work is pending; only
/// the two directional segments become disabled.
pub fn reception_recipient_navigator(
    ui:&mut Ui,name:&str,index:usize,total:usize,navigation_enabled:bool
)->Option<usize>{
    reception_recipient_navigator_with_feedback(ui,name,index,total,navigation_enabled,None)
}

/// The manual worksheet opts into single-delivery suppression and a transient
/// background tint. Other callers retain the original navigation presentation.
pub(crate) fn reception_recipient_navigator_with_feedback(
    ui:&mut Ui,name:&str,index:usize,total:usize,navigation_enabled:bool,
    manual_feedback:Option<f32>
)->Option<usize>{
    let (current,previous_enabled,next_enabled)=
        reception_recipient_navigation_state(index,total,navigation_enabled)?;
    // The shared section header owns its height independently of the navigator.
    // Single-delivery manual classification needs no duplicate name or control.
    if manual_feedback.is_some() && total<2{return None;}
    let feedback=manual_feedback.filter(|strength|*strength>0.0)
        .map(|strength|{
            let rest=theme::surface_palette(theme::SurfaceRole::Input,theme::VisualState::Normal).fill;
            let accent=theme::linked_preview_palette().fill;
            crate::ui_effects::blend_color(rest,accent,strength)
        });
    let wanted=theme::RECEPTION_RECIPIENT_NAV_WIDTH;
    let width=ui.available_width().min(wanted).max(0.0);
    if width<2.0*theme::RECEPTION_RECIPIENT_NAV_ARROW_WIDTH
        +theme::RECEPTION_RECIPIENT_NAV_COUNT_WIDTH
        +2.0*theme::FRAME_STROKE_WIDTH
    {return None;}
    let arrow_width=theme::RECEPTION_RECIPIENT_NAV_ARROW_WIDTH;
    let count_width=theme::RECEPTION_RECIPIENT_NAV_COUNT_WIDTH;
    let name_width=(width-2.0*theme::FRAME_STROKE_WIDTH
        -2.0*arrow_width-count_width).max(0.0);
    let (_,selected)=crate::ui_primitives::joined_selector_surface(
        ui,"reception-recipient-nav-header",width,
        |segments,inner|{
            let mut selected=None;
            segments.apply_shared_width(crate::ui_layout::geometry::CardWidthPolicy::Fixed,inner.width());
            crate::ui_layout::geometry::set_fixed_height(segments,inner.height());
            segments.spacing_mut().item_spacing=Vec2::ZERO;

            if let Some(fill)=feedback{
                crate::highlight::paint_parts(segments.painter(),inner,
                    crate::highlight::Geometry::Control,Some(fill),None);
            }
            let previous=crate::button::date_navigation_segment_button_with_fill(
                segments,arrow_width,previous_enabled,
                DateNavigationSegmentGlyph::Chevron(
                    ManagementChevronDirection::Left
                ),feedback
            );
            if previous.clicked(){selected=Some(current-1);}

            let fallback=format!("수취인 {}",current+1);
            let display=if name.trim().is_empty(){fallback.as_str()}else{name};
            let ink=theme::text_ink(theme::TextRole::Value,theme::TextState::Normal);
            let caption=typography::joined_selector_label(display,ink);
            let natural_width=egui::WidgetText::from(caption.clone()).into_galley(
                segments,Some(egui::TextWrapMode::Extend),f32::INFINITY,egui::TextStyle::Body
            ).size().x;
            let content_width=(name_width-2.0*theme::SPACE_8).max(0.0);
            let clipped=natural_width>content_width;
            let label=joined_selector_caption(segments,display,ink,
                Vec2::new(name_width,inner.height()),(content_width,inner.center().y),
                if clipped{Sense::click()}else{Sense::hover()});
            #[cfg(test)]
            crate::ui_test_support::record_control_response("recipient navigation label",&label,segments.clip_rect(),None);
            let label=overflow_tooltip(label,clipped,display);
            if clipped{
                crate::overlay::show_menu(&label,None,|popup|{
            popup.apply_shared_width(crate::ui_layout::geometry::CardWidthPolicy::UpperLimit,320.0);
                        popup.add(egui::Label::new(typography::body(display)).wrap());
                    });
            }

            let next=crate::button::date_navigation_segment_button_with_fill(
                segments,arrow_width,next_enabled,
                DateNavigationSegmentGlyph::Chevron(
                    ManagementChevronDirection::Right
                ),feedback
            );
            if next.clicked(){selected=Some(current+1);}

            joined_selector_caption(segments,&format!("{}/{}",current+1,total),
                theme::text_ink(theme::TextRole::Label,theme::TextState::Normal),
                Vec2::new(count_width,inner.height()),(count_width,inner.center().y),Sense::hover());
            paint_navigation_vertical_rules(segments,inner,[
                inner.left()+arrow_width,
                inner.left()+arrow_width+name_width,
                inner.left()+2.0*arrow_width+name_width
            ],theme::border_ink(theme::BorderRole::Divider));
            selected
        }
    );
    selected
}

/// Keep the native button's centering algorithm for passive pager captions;
/// a sized Label's own layout snaps its vertical origin a second time.
fn joined_selector_caption(
    ui:&mut Ui,text:&str,ink:egui::Color32,size:Vec2,
    (text_width,frame_center_y):(f32,f32),sense:Sense
)->egui::Response{
    let (rect,response)=ui.shared_allocate_exact_size(size,sense);
    let galley=egui::WidgetText::from(typography::joined_selector_label(text,ink))
        .into_galley(ui,Some(egui::TextWrapMode::Truncate),text_width,egui::TextStyle::Body);
    // Sub-segment allocation can snap by one physical pixel independently of
    // its perimeter (125% on Windows). Paint along the outer frame's axis.
    let origin=egui::pos2(rect.center().x,frame_center_y)-galley.rect.center().to_vec2();
    ui.painter().with_shared_clip(rect).galley(origin,galley,ink);
    response.widget_info(||egui::WidgetInfo::labeled(egui::WidgetType::Label,ui.is_enabled(),text));
    response
}

/// Shared date-picker calendar from the approved Order History screen.
/// Use the SAME popup, month navigation, selected-day style and 7-column
/// grid for all management date selectors; each caller supplies its own ID.
pub fn calendar_month_start(date: NaiveDate)->NaiveDate{
    NaiveDate::from_ymd_opt(date.year(),date.month(),1).unwrap_or(date)
}

pub fn shift_calendar_month(month:NaiveDate,offset:i32)->NaiveDate{
    let first=calendar_month_start(month);
    if offset>=0{
        first.checked_add_months(Months::new(offset as u32))
    }else{
        first.checked_sub_months(Months::new(offset.unsigned_abs()))
    }.unwrap_or(first)
}

pub fn calendar_dates(month:NaiveDate)->Vec<Option<NaiveDate>>{
    let first=calendar_month_start(month);
    let leading=first.weekday().num_days_from_monday() as usize;
    let next=shift_calendar_month(first,1);
    let days=next.pred_opt().map_or(31,|end|end.day() as usize);
    // Give spare whole weeks to the previous month without losing any current-month date.
    let leading=leading+((42-leading-days)/7)*7;
    (0..42).map(|index|{
        (index>=leading && index<leading+days)
            .then(||first.checked_add_signed(Days::days((index-leading) as i64)))
            .flatten()
    }).collect()
}

/// One 36pt allocation per date group. All children share the 34pt inset
/// and cannot extend hover painting into the outer rounded frame.
pub fn management_date_group<R>(
    ui:&mut Ui,id:&'static str,width:f32,
    add_contents:impl FnOnce(&mut Ui,Rect)->R
)->R{
    date_navigation_segmented_surface(
        ui,("management-date-group",id),Vec2::new(width,theme::INPUT_HEIGHT),
        add_contents
    ).1
}

fn paint_navigation_vertical_rules(
    ui:&Ui,inner:Rect,positions:impl IntoIterator<Item=f32>,color:Color32
){
    for x in positions{
        ui.painter().line_segment(
            [egui::pos2(x,inner.top()+4.0),egui::pos2(x,inner.bottom()-4.0)],
            Stroke::new(theme::SOFT_DIVIDER_WIDTH,color)
        );
    }
}

fn date_navigation_count_step_state(
    value:&str,current:usize,enabled:bool,minimum:usize,maximum:usize
)->(bool,bool){
    let step_count=value.parse::<usize>().unwrap_or(current);
    (
        enabled && step_count>minimum,
        enabled && step_count<maximum
    )
}

/// The editable delivery count is one segmented date-selector control:
/// minus | centered numeric editor | plus. The parent frame owns one border.
pub struct DateNavigationCountControlResponse{
    pub decrement_clicked:bool,
    pub increment_clicked:bool,
    pub input:Response,
    #[cfg(test)]
    pub rect:Rect,
    #[cfg(test)]
    decrement_rect:Rect,
    #[cfg(test)]
    increment_rect:Rect,
}

pub fn date_navigation_count_control(
    ui:&mut Ui,id_salt:impl std::hash::Hash,value:&mut String,
    current:usize,enabled:bool,minimum:usize,maximum:usize
)->DateNavigationCountControlResponse{
    let enabled=enabled && ui.is_enabled();
    let (decrement_enabled,increment_enabled)=date_navigation_count_step_state(
        value,current,enabled,minimum,maximum
    );
    let arrow_width=theme::MANAGEMENT_DATE_NAV_BUTTON_WIDTH;
    let input_width=64.0;
    // The inline date group (not the small popup calendar buttons) is the
    // master: 36pt outer height and 34pt interior.
    let height=theme::INPUT_HEIGHT;
    let width=2.0*arrow_width+input_width+2.0*theme::FRAME_STROKE_WIDTH;
    let (_rect,(decrement,input,increment))=
        date_navigation_segmented_surface(
            ui,id_salt,Vec2::new(width,height),|segments,inner|{
                let x1=inner.left()+arrow_width;
                let x2=inner.right()-arrow_width;
                let left=Rect::from_min_max(inner.min,egui::pos2(x1,inner.bottom()));
                let center=Rect::from_min_max(egui::pos2(x1,inner.top()),egui::pos2(x2,inner.bottom()));
                let right=Rect::from_min_max(egui::pos2(x2,inner.top()),inner.max);
                // Every segment gets its own fixed rectangle and ID. TextEdit
                // margins or a disabled button cannot shift the next segment.
                let mut minus=navigation_segment_child(segments,"count-minus",left,Layout::top_down(Align::Center));
                let decrement=date_navigation_segment_button(
                    &mut minus,arrow_width,
                    decrement_enabled,DateNavigationSegmentGlyph::CountStep{increase:false}
                );
                let mut entry=navigation_segment_child(segments,"count-value",center,Layout::centered_and_justified(egui::Direction::TopDown));
                entry.spacing_mut().interact_size=Vec2::ZERO;
                let hint=format!("{minimum}~{maximum}");
                let input=entry.add_enabled_ui(enabled,|entry|{
                    management_date_text_field_impl(
                        entry,value,center.width(),center.height(),hint.as_str(),Some(3)
                    )
                }).inner;
                let mut plus=navigation_segment_child(segments,"count-plus",right,Layout::top_down(Align::Center));
                let increment=date_navigation_segment_button(
                    &mut plus,arrow_width,
                    increment_enabled,DateNavigationSegmentGlyph::CountStep{increase:true}
                );
                paint_navigation_vertical_rules(segments,inner,[
                    inner.left()+arrow_width,
                    inner.left()+arrow_width+input_width
                ],theme::border_ink(theme::BorderRole::Standard));
                (decrement,input,increment)
            }
        );
    DateNavigationCountControlResponse{
        decrement_clicked:decrement.clicked(),input,increment_clicked:increment.clicked(),
        #[cfg(test)]
        rect:_rect,
        #[cfg(test)]
        decrement_rect:decrement.rect,
        #[cfg(test)]
        increment_rect:increment.rect,
    }
}

/// Shared calendar navigation: one frame around the two arrows and title.
fn calendar_nav_group(
    ui:&mut Ui,id:&'static str,width:f32,title:egui::RichText
)->i32{
    let arrow_width=theme::MANAGEMENT_DATE_NAV_BUTTON_WIDTH;
    date_navigation_segmented_surface(
        ui,id,Vec2::new(width,theme::INPUT_HEIGHT),|segments,inner|{
            let title_width=inner.width()-2.0*arrow_width;
            let previous=date_navigation_segment_button(
                segments,arrow_width,true,
                DateNavigationSegmentGlyph::Chevron(ManagementChevronDirection::Left)
            ).clicked();
            segments.shared_add_sized(
                Vec2::new(title_width,inner.height()),
                egui::Label::new(title).halign(Align::Center)
            );
            let next=date_navigation_segment_button(
                segments,arrow_width,true,
                DateNavigationSegmentGlyph::Chevron(ManagementChevronDirection::Right)
            ).clicked();
            paint_navigation_vertical_rules(segments,inner,[
                inner.left()+arrow_width,inner.right()-arrow_width
            ],theme::border_ink(theme::BorderRole::Divider));
            i32::from(next)-i32::from(previous)
        }
    ).1
}

/// A single popup for Order History and Excel export history. The header
/// has the exact width of the seven-column date grid, so the month label
/// and four navigation buttons remain aligned at every month length.
pub fn date_calendar(
    trigger:&egui::Response,month:&mut NaiveDate,selected:&str,
    grid_id:&'static str
)->Option<NaiveDate>{
    let mut chosen=None;
    let selected_date=NaiveDate::parse_from_str(selected,"%Y-%m-%d").ok();
    let today=(chrono::Utc::now()+Days::hours(9)).date_naive();
    crate::overlay::show_menu(trigger,None,|calendar|{
            calendar.spacing_mut().item_spacing=egui::vec2(
                CALENDAR_GRID_GAP,CALENDAR_GRID_GAP
            );
            calendar.apply_shared_width(crate::ui_layout::geometry::CardWidthPolicy::Fixed,CALENDAR_GRID_WIDTH);
            let holidays=crate::holiday_calendar::snapshot(calendar.ctx());
            calendar.horizontal(|nav|{
                let arrow_width=theme::MANAGEMENT_DATE_NAV_BUTTON_WIDTH;
                let frame_width=2.0*theme::FRAME_STROKE_WIDTH;
                let year_width=84.0+2.0*arrow_width+frame_width;
                let month_width=122.0+2.0*arrow_width+frame_width;
                // The month group is centered on the whole seven-column calendar,
                // not on the area remaining after the compact year control.
                nav.spacing_mut().item_spacing.x=
                    (CALENDAR_GRID_WIDTH-month_width)/2.0-year_width;
                let year_delta=calendar_nav_group(
                    nav,"calendar-year",year_width,
                    typography::calendar_selector_label(&format!("{}년",month.year()),
                        theme::text_ink(theme::TextRole::Heading,theme::TextState::Normal),true)
                );
                if year_delta!=0{
                    *month=shift_calendar_month(*month,year_delta*12);
                }
                let month_delta=calendar_nav_group(
                    nav,"calendar-month",month_width,
                    typography::section_heading(
                        &format!("{}월 ({})",month.month(),month.format("%b"))
                    )
                );
                if month_delta!=0{
                    *month=shift_calendar_month(*month,month_delta);
                }
            });
            if !crate::holiday_calendar::has_year(&holidays,month.year()){
                calendar.shared_add_sized(
                    egui::vec2(CALENDAR_GRID_WIDTH,theme::ACTION_STANDARD_HEIGHT),
                    egui::Label::new(typography::caption("공휴일 정보 미수신")).halign(Align::Center)
                );
            }
            calendar.add_space(theme::SPACE_8);
            crate::ui_primitives::soft_divider(calendar);
            calendar.add_space(theme::SPACE_4);
            let width=CALENDAR_DAY_WIDTH;
            let cell_size=egui::vec2(width,CALENDAR_DAY_HEIGHT);
            let dates=calendar_dates(*month);
            let first=calendar_month_start(*month);
            let leading=dates.iter().position(Option::is_some).unwrap_or(0) as i64;
            egui::Grid::new(grid_id)
                .num_columns(7)
                .spacing(egui::vec2(
                    CALENDAR_GRID_GAP,CALENDAR_GRID_GAP
                ))
                .show(calendar,|grid|{
                    for (column,day) in ["월","화","수","목","금","토","일"].into_iter().enumerate(){
                        let ink=match column{
                            5=>theme::ReviewTone::Info.palette().3,
                            6=>theme::ReviewTone::Error.text_color(),
                            _=>theme::text_ink(theme::TextRole::Metadata,theme::TextState::Normal),
                        };
                        theme::role_surface_frame(theme::SurfaceRole::TableHeader,theme::VisualState::Normal,0)
                            .show(grid,|cell|{
                                cell.shared_add_sized(
                                    egui::vec2(width-2.0*theme::FRAME_STROKE_WIDTH,theme::ACTION_STANDARD_HEIGHT-2.0*theme::FRAME_STROKE_WIDTH),
                                    egui::Label::new(typography::calendar_selector_label(day,ink,false)).halign(Align::Center),
                                );
                            });
                    }
                    grid.end_row();
                    for (index,day) in dates.iter().enumerate(){
                        let in_month=day.is_some();
                        let date=(*day).or_else(||first.checked_add_signed(Days::days(index as i64-leading)));
                        if let Some(date)=date{
                            let holiday=crate::holiday_calendar::name(&holidays,date);
                            let ink=if !in_month{theme::text_ink(theme::TextRole::Value,theme::TextState::Disabled)}
                                else if holiday.is_some()||index%7==6{theme::ReviewTone::Error.text_color()}
                                else if index%7==5{theme::ReviewTone::Info.palette().3}
                                else{theme::text_ink(theme::TextRole::Value,theme::TextState::Normal)};
                            let response=crate::button::calendar_day(grid,&date.day().to_string(),cell_size,selected_date==Some(date),date==today,in_month,holiday,ink);
                            // Keep the full name accessible if a long label is elided.
                            let response=if let Some(name)=holiday{overflow_tooltip(response,true,name)}else{response};
                            if response.clicked(){
                                *month=calendar_month_start(date);
                                chosen=Some(date);
                                grid.close();
                            }
                        }else{
                            grid.shared_allocate_space(cell_size);
                        }
                        if index%7==6{grid.end_row();}
                    }
                });
        });
    chosen
}

#[cfg(test)]
mod date_navigation_segmented_control_tests{
    use super::*;
    use crate::ui_layout::geometry::SharedUiClipExt as _;

    #[test]
    fn native_management_controls_render_sixteen_without_clipping(){
        let ctx=test_context();
        let screen=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(1920.0,1080.0));
        let mut from="2026-12-10".to_owned();
        let mut to="2026-12-21".to_owned();
        let mut from_month=NaiveDate::from_ymd_opt(2026,12,1).unwrap();
        let mut to_month=from_month;
        let mut selection=0;
        let output=ctx.run(egui::RawInput{screen_rect:Some(screen),..Default::default()},|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                ui.horizontal(|row|{
                    let _=crate::dropdown::management_dropdown(row,"Date basis",180.0,true,|_|{});
                    let _=excel_export_date_controls(row,&mut from,&mut to,&mut from_month,&mut to_month,false);
                    let _=crate::button::action(row,"Primary action",theme::ButtonRole::Primary,true);
                });
                let _=crate::dropdown::management_dropdown_option(ui,&mut selection,1,"Filter option");
                let label=typography::inline_body_values(&[("Mixed ",None),("1,000",Some(typography::DataValueKind::Money))]);
                let _=crate::dropdown::management_dropdown_values(ui,&label,180.0,true,false,|_|{});
                let _=crate::button::calendar_day(ui,"31",Vec2::new(72.0,68.0),false,false,true,None,Color32::WHITE);
            });
        });
        for label in ["Date basis","2026-12-10","2026-12-21","\u{ae30}\u{ac04} \u{c804}\u{ccb4}",
            "Primary action","Filter option","Mixed 1,000","31"]{
            let _:Vec<_>=output.shapes.iter().filter_map(|shape|{
                if let egui::Shape::Text(text)=&shape.shape{
                    if text.galley.text()==label && text.galley.mesh_bounds.is_positive(){
                        assert!(text.galley.job.sections.iter().all(|section|section.format.font_id.size==16.0),
                            "{label}: {:?}",text.galley.job.sections);
                        let ink=text.galley.mesh_bounds.translate(text.pos.to_vec2());
                        assert!(shape.clip_rect.expand(0.75).contains_rect(ink),"{label}: {ink:?} clipped by {:?}",shape.clip_rect);
                        return Some(());
                    }
                }
                None
            }).collect::<Vec<_>>().into_iter().enumerate().map(|(index,())|{
                assert!(index<3,"duplicated visible text: {label}");
            }).collect();
            assert!(!crate::ui_test_support::painted_text_rects(&output,label).is_empty(),"missing control text: {label}");
        }
    }

    #[test]
    fn shared_navigation_child_retains_id_rect_clip_and_parent_cursor(){
        let ctx=test_context();
        let mut observed=Vec::new();
        for shared in [false,true]{
            let _=ctx.run(egui::RawInput::default(),|ctx|{
                egui::CentralPanel::default().show(ctx,|ui|{
                    let (rect,_)=ui.shared_allocate_exact_size(Vec2::new(112.0,36.0),Sense::hover());
                    let slot=rect.shrink(1.0);
                    let before=ui.available_rect_before_wrap().min;
                    let child=if shared{
                        navigation_segment_child(ui,"geometry",slot,Layout::top_down(Align::Center))
                    }else{
                        let mut child=ui.new_child(UiBuilder::new().id_salt("geometry")
                            .aligned_max_rect(slot).layout(Layout::top_down(Align::Center)));
                        child.restrict_shared_clip(slot.intersect(ui.clip_rect()));
                        child
                    };
                    observed.push((child.id(),child.max_rect(),child.clip_rect(),before,
                        ui.available_rect_before_wrap().min));
                });
            });
        }
        assert_eq!(observed[0],observed[1]);
        assert_eq!(observed[1].3,observed[1].4);
    }


    #[test]
    fn shipment_count_is_one_outer_frame_with_three_adjacent_segments(){
        let ctx=test_context();
        let mut value="2".to_owned();
        let mut rendered=None;
        let _=ctx.run(egui::RawInput::default(),|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                rendered=Some(date_navigation_count_control(
                    ui,"test-shipment-count",&mut value,2,true,1,100
                ));
            });
        });
        let control=rendered.expect("count control must render");
        assert_eq!(control.rect.height(),theme::INPUT_HEIGHT);
        assert_eq!(control.input.rect.height(),theme::ACTION_STANDARD_HEIGHT);
        assert_eq!(control.input.rect.width(),64.0);
        let expected_input_left=control.rect.left()
            +theme::FRAME_STROKE_WIDTH+theme::MANAGEMENT_DATE_NAV_BUTTON_WIDTH;
        assert!(
            (control.input.rect.left()-expected_input_left).abs()<0.5,
            "numeric editor must sit directly between the two 28pt arrow segments"
        );
        let expected_input_right=control.rect.right()
            -theme::FRAME_STROKE_WIDTH-theme::MANAGEMENT_DATE_NAV_BUTTON_WIDTH;
        assert!(
            (control.input.rect.right()-expected_input_right).abs()<0.5,
            "the plus segment must directly follow the numeric editor"
        );
    }

    #[test]
    fn shipment_count_segments_do_not_overflow_in_actual_horizontal_row(){
        for (value,enabled) in [("1",true),("50",true),("100",true),("1",false)]{
            let ctx=test_context();
            let mut value=value.to_owned();
            let current=value.parse().unwrap();
            let mut rendered=None;
            let _=ctx.run(egui::RawInput::default(),|ctx|{
                egui::CentralPanel::default().show(ctx,|ui|{
                    ui.horizontal(|row|{
                        let label=form_field_label(row,"배송 건수");
                        let control=date_navigation_count_control(
                            row,"count-geometry",&mut value,current,enabled,1,100
                        );
                        let unit=form_field_label(row,"건");
                        rendered=Some((control,label.rect,unit.rect));
                    });
                });
            });
            let (control,label,unit)=rendered.unwrap();
            assert_eq!(control.rect.height(),theme::INPUT_HEIGHT);
            assert_eq!(label.height(),control.rect.height());
            assert_eq!(unit.height(),control.rect.height());
            assert!((label.center().y-control.rect.center().y).abs()<0.5);
            assert!((unit.center().y-control.rect.center().y).abs()<0.5);
            let inner=control.rect.shrink(theme::FRAME_STROKE_WIDTH);
            for segment in [control.decrement_rect,control.input.rect,control.increment_rect]{
                assert!(inner.expand(0.5).contains(segment.min)
                    && inner.expand(0.5).contains(segment.max),
                    "segment outside outer frame: {segment:?}, inner={inner:?}");
                assert!((segment.center().y-inner.center().y).abs()<0.6,
                    "segment is vertically off-center");
            }
            assert!((control.decrement_rect.right()-control.input.rect.left()).abs()<0.6);
            assert!((control.input.rect.right()-control.increment_rect.left()).abs()<0.6);
            assert!(unit.left()>=control.rect.right()-0.5,
                "parent cursor must advance exactly once past the control");
        }
    }

    #[test]
    fn count_step_symbols_are_centered_vector_strokes_in_the_rendered_control(){
        let ctx=test_context();
        let mut value="2".to_owned();
        let mut rendered=None;
        let output=ctx.run(egui::RawInput::default(),|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                ui.horizontal(|row|{
                    form_field_label(row,"배송 건수");
                    rendered=Some(date_navigation_count_control(
                        row,"count-symbols",&mut value,2,true,1,100
                    ));
                    form_field_label(row,"건");
                });
            });
        });
        let control=rendered.unwrap();
        let minus=control.decrement_rect.center();
        let plus=control.increment_rect.center();
        let expected=[
            [minus-egui::vec2(4.0,0.0),minus+egui::vec2(4.0,0.0)],
            [plus-egui::vec2(4.0,0.0),plus+egui::vec2(4.0,0.0)],
            [plus-egui::vec2(0.0,4.0),plus+egui::vec2(0.0,4.0)],
        ];
        for endpoints in expected{
            assert!(output.shapes.iter().any(|paint|
                matches!(&paint.shape,egui::Shape::LineSegment{points,stroke}
                    if *points==endpoints && (stroke.width-1.8).abs()<0.01
                        && stroke.color==theme::text_ink(theme::TextRole::Value,theme::TextState::Normal))
            ),"missing centered count symbol stroke: {endpoints:?}");
        }
        let source=include_str!("navigation.rs");
        let count=source.split("pub fn date_navigation_count_control(").nth(1).unwrap()
            .split("/// Shared calendar navigation").next().unwrap();
        assert!(count.contains("management_date_text_field_impl("));
        assert!(!count.contains("numeric_editor_font("));
        assert_eq!(control.rect.height(),theme::INPUT_HEIGHT);
    }

    #[test]
    fn count_stepper_palette_distinguishes_actions_from_editor_and_disabled_end_stops(){
        let (_,fill,ink,_)=crate::button::action_style(theme::ButtonRole::Standard,true,false);
        assert_eq!((fill,ink),(theme::surface_palette(theme::SurfaceRole::Button,theme::VisualState::Normal).fill,theme::text_ink(theme::TextRole::Value,theme::TextState::Normal)));
        let (_,fill,ink,_)=crate::button::action_style(theme::ButtonRole::Standard,false,false);
        assert_eq!((fill,ink),(theme::surface_palette(theme::SurfaceRole::Button,theme::VisualState::Disabled).fill,theme::text_ink(theme::TextRole::Value,theme::TextState::Disabled)));
        assert!(theme::surface_palette(theme::SurfaceRole::Button,theme::VisualState::Normal).fill.r()>theme::surface_palette(theme::SurfaceRole::Input,theme::VisualState::Normal).fill.r());
        assert!(theme::surface_palette(theme::SurfaceRole::Input,theme::VisualState::Normal).fill.r()>theme::surface_palette(theme::SurfaceRole::Button,theme::VisualState::Disabled).fill.r());
        assert!(theme::text_ink(theme::TextRole::Value,theme::TextState::Normal).r()>theme::text_ink(theme::TextRole::Value,theme::TextState::Disabled).r());
    }

    #[test]
    fn count_stepper_bounds_follow_the_visible_draft_value(){
        assert_eq!(date_navigation_count_step_state("1",2,true,1,100),(false,true));
        assert_eq!(date_navigation_count_step_state("100",2,true,1,100),(true,false));
        assert_eq!(date_navigation_count_step_state("",2,true,1,100),(true,true));
        assert_eq!(date_navigation_count_step_state("0",2,true,1,100),(false,true));
        assert_eq!(date_navigation_count_step_state("101",2,true,1,100),(true,false));
        assert_eq!(date_navigation_count_step_state("2",2,false,1,100),(false,false));
    }

    #[test]
    fn focused_recipient_arrow_fits_the_joined_pager(){
        use crate::ui_test_support::{begin_component_geometry,finish_component_geometry};
        for scale in [1.0,1.25,1.5]{
            let ctx=test_context();
            ctx.set_pixels_per_point(scale);
            let screen=Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(410.0,220.0));
            let frame=|events|{
                begin_component_geometry();
                let out=ctx.run(egui::RawInput{screen_rect:Some(screen),events,..Default::default()},|ctx|{
                    egui::CentralPanel::default().show(ctx,|ui|{
                        reception_recipient_navigator(ui,"테스트 수취인",0,3,true);
                    });
                });
                (out,finish_component_geometry(screen))
            };
            let (_,before)=frame(vec![]);
            let arrow=before.iter().filter(|sample|sample.role=="navigation segment").nth(1).unwrap();
            let pos=arrow.rect.center();
            let _=frame(vec![egui::Event::PointerMoved(pos)]);
            let (out,geometry)=frame(vec![egui::Event::PointerMoved(pos)]);
            let arrow=geometry.iter().filter(|sample|sample.role=="navigation segment").nth(1).unwrap();
            let epsilon=0.5/out.pixels_per_point;
            assert!(arrow.clip.expand(epsilon).contains_rect(arrow.rect),"native arrow clipped at {scale}: {arrow:?}");
            assert!((arrow.rect.center().y-arrow.clip.center().y).abs()<=epsilon);
            let focus=theme::border_ink(theme::BorderRole::Focus);
            assert!(out.shapes.iter().any(|paint|match &paint.shape{
                egui::Shape::Rect(rect) if rect.stroke.color==focus=>
                    rect.rect.contains(pos)&&paint.clip_rect.expand(epsilon).contains_rect(rect.rect),
                _=>false,
            }),"missing complete hover outline at {scale}");
        }
    }
    #[test]
    fn single_recipient_still_allocates_name_and_one_of_one_navigator(){
        let ctx=test_context();
        let mut consumed_height=0.0;
        let _=ctx.run(egui::RawInput::default(),|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                let before=ui.cursor().min.y;
                let selected=reception_recipient_navigator(
                    ui,"권기엽",0,1,false
                );
                assert_eq!(selected,None);
                consumed_height=ui.cursor().min.y-before;
            });
        });
        assert!(
            consumed_height>=theme::SECTION_HEADER_HEIGHT-0.5,
            "the 1/1 recipient navigator must remain allocated even with both arrows disabled"
        );
    }
}

/// Shared horizontal date-control rhythm used by history and export toolbars.
pub(crate) fn apply_management_date_control_spacing(ui:&mut eframe::egui::Ui){
    ui.spacing_mut().item_spacing.x=crate::theme::MANAGEMENT_DATE_CONTROL_GAP;
}

/// Reserve two compact date rows with a common right edge and shared gap.
pub(crate) fn compact_date_range_rows(ui:&mut Ui,first_width:f32,second_width:f32)->(Rect,Rect){
    let width=ui.available_width().max(1.0);
    let (area,_)=ui.shared_allocate_exact_size(Vec2::new(width,theme::INPUT_HEIGHT*2.0+theme::SPACE_8),Sense::hover());
    let row=|desired:f32,top:f32|{
        let w=desired.min(width);
        Rect::from_min_size(egui::pos2(area.right()-w,top),Vec2::new(w,theme::INPUT_HEIGHT))
    };
    (row(first_width,area.top()),row(second_width,area.top()+theme::INPUT_HEIGHT+theme::SPACE_8))
}
pub(crate) fn date_range_separator(ui:&mut Ui){
    let (rect,_)=ui.shared_allocate_exact_size(Vec2::new(theme::MANAGEMENT_DATE_RANGE_SEPARATOR_WIDTH,theme::INPUT_HEIGHT),Sense::hover());
    ui.painter().text(rect.center(),egui::Align2::CENTER_CENTER,"~",
        typography::metadata_font(),theme::text_ink(theme::TextRole::Metadata,theme::TextState::Normal));
}

const MANAGEMENT_RANGE_DATE_FIELD_WIDTH:f32=106.0;
const MANAGEMENT_RANGE_DATE_GROUP_WIDTH:f32=2.0*theme::MANAGEMENT_DATE_NAV_BUTTON_WIDTH
    +MANAGEMENT_RANGE_DATE_FIELD_WIDTH+theme::MANAGEMENT_DATE_CALENDAR_BUTTON_WIDTH
    +2.0*theme::FRAME_STROKE_WIDTH;
fn range_seoul_today()->String{
    chrono::Utc::now().with_timezone(&chrono::FixedOffset::east_opt(9*3600).expect("Seoul offset"))
        .format("%Y-%m-%d").to_string()
}
pub(crate) fn range_move_date(value:&str,step:i64)->String{
    let fallback=range_seoul_today();
    let base=if value.is_empty(){fallback.as_str()}else{value};
    NaiveDate::parse_from_str(base,"%Y-%m-%d").ok()
        .and_then(|date|date.checked_add_signed(Days::days(step)))
        .map(|date|date.format("%Y-%m-%d").to_string())
        .unwrap_or_else(||value.to_owned())
}
pub(crate) fn range_date_picker(
    ui:&mut Ui,all_dates:bool,date:&mut String,month:&mut NaiveDate,
    id:&'static str
)->bool{
    range_date_picker_with_notice(ui,all_dates,date,month,id,"history.date")
}
pub(crate) fn range_date_picker_with_notice(
    ui:&mut Ui,all_dates:bool,date:&mut String,month:&mut NaiveDate,
    id:&'static str,notice:&'static str
)->bool{
    const PREV:f32=theme::MANAGEMENT_DATE_NAV_BUTTON_WIDTH;
    const NEXT:f32=theme::MANAGEMENT_DATE_NAV_BUTTON_WIDTH;
    const CALENDAR:f32=theme::MANAGEMENT_DATE_CALENDAR_BUTTON_WIDTH;
    const INNER_HEIGHT:f32=theme::ACTION_STANDARD_HEIGHT;
    let mut changed=false;
    crate::navigation::management_date_group(ui,id,MANAGEMENT_RANGE_DATE_GROUP_WIDTH,|row,inner|{
            let prev=crate::button::management_date_segment(
                row,"‹",PREV,crate::button::ManagementDateSegmentEdge::Leading
            )
                ;
            if prev.clicked(){
                crate::floating_notice::action_rect(row.ctx(),notice,prev.rect);
                *date=range_move_date(date,-1);
                changed=true;
            }
            let edit=crate::input::management_date_text_field(
                row,date,MANAGEMENT_RANGE_DATE_FIELD_WIDTH,INNER_HEIGHT,
                if all_dates{"전체"}else{"YYYY-MM-DD"}
            );
            crate::floating_notice::sized_text_caret(
                row,notice,&edit,date,
                typography::date_control_font(),
                true,2.0
            );
            changed|=edit.changed();
            let next=crate::button::management_date_segment(
                row,"›",NEXT,crate::button::ManagementDateSegmentEdge::Middle
            )
                ;
            debug_assert!((prev.rect.width()-next.rect.width()).abs()<0.01);
            if next.clicked(){
                crate::floating_notice::action_rect(row.ctx(),notice,next.rect);
                *date=range_move_date(date,1);
                changed=true;
            }
            let trigger=crate::button::management_date_segment(
                row,"📅",CALENDAR,crate::button::ManagementDateSegmentEdge::Trailing
            )
                ;
            if trigger.clicked(){
                let day=NaiveDate::parse_from_str(date,"%Y-%m-%d")
                    .unwrap_or_else(|_|NaiveDate::parse_from_str(
                        &range_seoul_today(),"%Y-%m-%d").expect("valid today"));
                *month=calendar_month_start(day);
            }
            if let Some(day)=crate::navigation::date_calendar(
                &trigger,month,date,id
            ){
                crate::floating_notice::action_rect(row.ctx(),notice,trigger.rect);
                *date=day.format("%Y-%m-%d").to_string();
                changed=true;
            }
            for x in [prev.rect.right(),edit.rect.right(),next.rect.right()]{
                row.painter().line_segment(
                    [egui::pos2(x,inner.top()+4.0),
                     egui::pos2(x,inner.bottom()-4.0)],
                    Stroke::new(theme::SOFT_DIVIDER_WIDTH,theme::border_ink(theme::BorderRole::Divider))
                );
            }
        }
    );
    changed
}

/// Excel export history reuses the approved Order History calendar,
/// date field, chevrons, date separator and all-dates action. Unlike order
/// history it has only one date basis: the Excel file's creation date.
pub(crate) fn excel_export_date_controls_width(ui:&Ui)->f32{
    2.0*MANAGEMENT_RANGE_DATE_GROUP_WIDTH+theme::MANAGEMENT_DATE_RANGE_SEPARATOR_WIDTH
        +3.0*theme::MANAGEMENT_DATE_CONTROL_GAP
        +crate::button::navigation_intrinsic_width(ui,"기간 전체",theme::ButtonRole::Standard)
        +theme::SPACE_2
}

pub(crate) fn excel_export_date_controls(
    ui:&mut Ui,from:&mut String,to:&mut String,
    from_month:&mut NaiveDate,to_month:&mut NaiveDate,compact:bool
)->bool{
    let mut changed=false;
    crate::navigation::apply_management_date_control_spacing(ui);
    if compact{
        let (first,second)=crate::navigation::compact_date_range_rows(ui,f32::INFINITY,f32::INFINITY);
        ui.scope_builder(egui::UiBuilder::new().id_salt("excel-export-from-line")
            .aligned_max_rect(first)
            .layout(egui::Layout::left_to_right(Align::Center)
                .with_main_align(Align::Max)),|line|{
                line.apply_shared_width(crate::ui_layout::geometry::CardWidthPolicy::Fixed,first.width());
                crate::navigation::apply_management_date_control_spacing(line);
                let all_dates=from.is_empty()&&to.is_empty();
                changed|=range_date_picker(line,all_dates,from,from_month,
                    "excel-export-from-calendar");
            });
        ui.scope_builder(egui::UiBuilder::new().id_salt("excel-export-to-line")
            .aligned_max_rect(second)
            .layout(egui::Layout::left_to_right(Align::Center)
                .with_main_align(Align::Max)),|line|{
                line.apply_shared_width(crate::ui_layout::geometry::CardWidthPolicy::Fixed,second.width());
                crate::navigation::apply_management_date_control_spacing(line);
                changed|=excel_export_date_end(line,from,to,to_month);
            });
    }else{
        let all_dates=from.is_empty()&&to.is_empty();
        changed|=range_date_picker(
            ui,all_dates,from,from_month,"excel-export-from-calendar");
        changed|=excel_export_date_end(ui,from,to,to_month);
    }
    if changed{
        if let Ok(day)=NaiveDate::parse_from_str(from,"%Y-%m-%d"){
            *from_month=calendar_month_start(day);
        }
        if let Ok(day)=NaiveDate::parse_from_str(to,"%Y-%m-%d"){
            *to_month=calendar_month_start(day);
        }
    }
    changed
}

fn excel_export_date_end(
    ui:&mut Ui,from:&mut String,to:&mut String,to_month:&mut NaiveDate
)->bool{
    crate::navigation::date_range_separator(ui);
    let all_dates=from.is_empty()&&to.is_empty();
    let mut changed=range_date_picker(
        ui,all_dates,to,to_month,"excel-export-to-calendar"
    );
    if crate::button::action(ui,"기간 전체",theme::ButtonRole::Standard,
        !from.is_empty()||!to.is_empty()).clicked(){
        from.clear();to.clear();changed=true;
    }
    changed
}

