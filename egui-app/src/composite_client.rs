//! Shared client summaries, tier badges and client rows.
use crate::ui_layout::geometry::SharedUiClipExt as _;
use crate::ui_layout::geometry::SharedPainterClipExt as _;
use crate::ui_layout::geometry::SharedAllocationExt as _;
use crate::ui_layout::geometry::AlignedUiBuilderExt as _;
use eframe::egui::{self,Align,Color32,Layout,Rect,Response,Sense,Ui,Vec2};
use crate::{theme,typography};
use crate::ui_primitives::{text_exceeds_rect,overflow_region_tooltip};
use crate::table::{paint_table_galley,management_client_column_widths,management_client_column_edges,paint_management_row_surface,paint_management_row_edge,management_master_column_rules};
use crate::card::paint_reception_client_summary_surface;
use crate::text_fit::fitted_client_name;

/// Flat navigation choice: no table header, stripes or row rules.
/// A product with a state caption retains its two-line height.
/// Painting is confined to the reserved fixed-height rectangle, so hover
/// and selected styles never change the following row positions.
pub fn management_chooser_row(
    ui:&mut Ui,title:&str,status:&str,selected:bool
)->Response{
    chooser_row(ui,title,status,selected,false)
}

/// Compact message navigation always shows the title and status inline.
pub(crate) fn message_chooser_row(ui:&mut Ui,title:&str,status:&str,selected:bool)->Response{
    chooser_row(ui,title,status,selected,true)
}

fn chooser_row(ui:&mut Ui,title:&str,status:&str,selected:bool,inline:bool)->Response{
    let width=ui.available_width().max(1.0);
    let height=if inline||status.is_empty(){theme::MANAGEMENT_CHOOSER_SINGLE_ROW_HEIGHT}
        else{theme::MANAGEMENT_CHOOSER_ROW_HEIGHT};
    let (rect,response)=ui.shared_allocate_exact_size(
        Vec2::new(width,height),Sense::click()
    );
    #[cfg(test)]
    crate::ui_test_support::record_highlight_target("chooser row",rect,ui.clip_rect());
    #[cfg(test)]
    crate::ui_test_support::record_control_response("chooser row",&response,ui.clip_rect(),None);
    let painter=ui.painter().clone();
    let highlight=if selected{Some(crate::highlight::Role::LinkedPreview)}
        else if response.hovered(){Some(crate::highlight::Role::RowHover)}else{None};
    if let Some(role)=highlight{
        crate::highlight::paint_fill(&painter,rect,crate::highlight::Geometry::Control,role);
    }
    let text_ink=if selected{theme::linked_preview_palette().text}
        else{theme::text_ink(theme::TextRole::Value,theme::TextState::Normal)};
    if inline{
        let metadata=theme::text_ink(theme::TextRole::Metadata,theme::TextState::Normal);
        let caption=if status.is_empty(){title.to_owned()}else{format!("{title}    {status}")};
        let mut job=egui::text::LayoutJob::default();
        job.wrap.max_rows=1;
        job.wrap.max_width=(width-2.0*theme::SPACE_12).max(1.0);
        job.append(title,0.0,egui::TextFormat::simple(typography::input_control_font(),text_ink));
        if !status.is_empty(){
            job.append(&caption[title.len()..],0.0,egui::TextFormat::simple(typography::input_control_font(),metadata));
        }
        let galley=ui.fonts_mut(|fonts|fonts.layout_job(job));
        let overflow=galley.elided;
        let bounds=galley.mesh_bounds;
        let y=rect.center().y-if bounds.is_positive(){bounds.center().y}else{galley.size().y/2.0};
        painter.with_shared_clip(rect.shrink2(egui::vec2(theme::SPACE_12,0.0)))
            .galley(egui::pos2(rect.left()+theme::SPACE_12,y),galley,text_ink);
        return crate::ui_primitives::overflow_tooltip(response,overflow,&caption)
            .on_hover_cursor(egui::CursorIcon::PointingHand);
    }
    let primary=egui::WidgetText::from(typography::body(title).color(text_ink))
        .into_galley(ui,Some(egui::TextWrapMode::Extend),f32::INFINITY,egui::TextStyle::Body);
    // Single-line choices belong to named template groups; product choices
    // retain their existing inset and two-line status layout.
    let text_inset=if status.is_empty(){theme::SPACE_24}else{theme::SPACE_12};
    let overflow=primary.size().x>(width-text_inset-theme::SPACE_12).max(0.0);
    let secondary=(!status.is_empty()).then(||typography::client_table_metadata_galley(
        ui,status,theme::text_ink(theme::TextRole::Metadata,theme::TextState::Normal)
    ));
    let lines=primary.size().y+secondary.as_ref().map_or(0.0,|line|line.size().y+theme::SPACE_4);
    let x=(rect.left()+text_inset).min(rect.right());
    let y=rect.center().y-lines/2.0;
    let content_rect=Rect::from_min_max(
        egui::pos2(x,rect.top()),egui::pos2(rect.right()-theme::SPACE_12,rect.bottom())
    );
    let ink=painter.with_shared_clip(content_rect);
    ink.galley(egui::pos2(x,y),primary,text_ink);
    if let Some(secondary)=secondary{
        ink.galley(
            egui::pos2(x,y+lines-secondary.size().y),
            secondary,theme::text_ink(theme::TextRole::Metadata,theme::TextState::Normal)
        );
    }
    crate::ui_primitives::overflow_tooltip(
        response.on_hover_cursor(egui::CursorIcon::PointingHand),overflow,title
    )
}

/// Read-only presentation of a canonical client. Used by both management
/// rows and the compact Reception card; never modifies billing or matching.
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct ClientDisplaySummary{
    pub name:String,pub tier:String,pub tier_name:String,pub address:String,
    pub phone:String,pub mobile:String,pub conditions:String,
}

pub fn client_tier_label<'a>(settings:&'a serde_json::Value,tier:&str)->&'a str{
    bando_data_access::price_tiers::name(settings,tier)
}

pub fn client_exception_terms(client:&serde_json::Value)->String{
    let mut flags=Vec::new();
    if client["payment"].as_str()==Some("POSTPAID"){flags.push("후불");}
    if client["defaultApplyVat"].as_bool().unwrap_or(false){
        flags.push("부가세 포함");
    }
    if client["shippingFeeExcluded"].as_bool().unwrap_or(false){
        flags.push("운임 청구 제외");
    }
    if client["active"]==serde_json::Value::Bool(false){
        flags.push("거래 중지");
    }
    flags.join(" / ")
}

impl ClientDisplaySummary{
    pub fn from_client(client:&serde_json::Value)->Self{
        Self::from_client_with_settings(client,&serde_json::Value::Null)
    }
    pub fn from_client_with_settings(client:&serde_json::Value,settings:&serde_json::Value)->Self{
        let field=|key:&str|client.get(key)
            .and_then(serde_json::Value::as_str).unwrap_or("").to_owned();
        let name=client.get("name").and_then(serde_json::Value::as_str)
            .filter(|s|!s.trim().is_empty())
            .or_else(||client.get("displayName").and_then(serde_json::Value::as_str))
            .unwrap_or("").to_owned();
        let tier=field("tier");
        Self{name,tier_name:client_tier_label(settings,&tier).to_owned(),tier,address:field("address"),
            phone:field("phone"),mobile:field("mobile"),
            conditions:client_exception_terms(client)}
    }
    pub fn primary_phone(&self)->&str{
        if self.phone.trim().is_empty(){&self.mobile}else{&self.phone}
    }
    pub fn secondary_mobile(&self)->&str{
        if self.phone.trim().is_empty() || self.mobile.trim().is_empty()
            || self.phone==self.mobile{""}else{&self.mobile}
    }
}

/// The tier palette belongs to the shared design system. Badge geometry is
/// painted inside the client column and cannot expand the row's layout.
fn client_tier_colors(tier:&str)->(Color32,Color32) {
    use theme::ClientTierRole;
    theme::client_tier_palette(match tier {
        "wholesale"=>ClientTierRole::Wholesale,
        "semi"=>ClientTierRole::Semi,
        "retail"=>ClientTierRole::Retail,
        "special"=>ClientTierRole::Special,
        "price4"=>ClientTierRole::Price4,
        "price5"=>ClientTierRole::Price5,
        _=>ClientTierRole::Unclassified,
    })
}

/// Shared measured badge: the longest label (가격3) controls width.
/// Both the management table and Reception render through this painter.
fn paint_client_tier_badge(ui:&Ui,cell:Rect,label:&str,tier:&str)->Rect{
    let (fill,ink)=client_tier_colors(tier);
    let galley=typography::client_table_metadata_galley(ui,label,ink);
    let widest=typography::client_table_metadata_galley(ui,"가격3",ink);
    let width=(widest.size().x.max(galley.size().x)+theme::SPACE_8)
        .min(cell.width().max(0.0));
    let height=widest.size().y.max(galley.size().y)+theme::SPACE_4;
    let badge=Rect::from_min_size(
        egui::pos2(cell.left(),cell.center().y-height/2.0),
        Vec2::new(width,height)
    );
    ui.painter().with_shared_clip(cell).rect_filled(
        badge,theme::CONTROL_RADIUS as f32,fill
    );
    paint_table_galley(
        ui,badge,badge.left()+(badge.width()-galley.size().x)/2.0,galley,ink
    );
    badge
}

/// Keep names and the first exceptional condition adjacent on a compact
/// card. The management table's address column may expand; the intake card's
/// name must never use that empty width as a spacer.
fn client_card_name_limit(
    available:f32,name_width:f32,terms_width:f32,has_terms:bool
)->f32{
    let available=available.max(0.0);
    if !has_terms || available<=160.0{return name_width.min(available);}
    let reserved=terms_width.min(available*0.45)+theme::SPACE_8;
    name_width.min((available-reserved).max(0.0))
}

/// Keep the exact client surface when workflow permissions change.
pub fn reception_client_summary_card_editable(
    ui:&mut Ui,rect:Rect,linked:bool,
    summary:Option<&ClientDisplaySummary>,fallback:&str,editable:bool,
)->bool{
    reception_identity_card(ui,rect,summary,fallback,editable,
        if linked{"변경"}else{"거래처 찾기"},if linked{76.0}else{112.0})
}

pub(crate) fn reception_identity_card(
    ui:&mut Ui,rect:Rect,summary:Option<&ClientDisplaySummary>,fallback:&str,
    editable:bool,button_label:&str,button_width:f32,
)->bool{
    paint_reception_client_summary_surface(ui,rect);
    if rect.width()<40.0||rect.height()<18.0{return false;}
    let inset=theme::SPACE_12.min(rect.width()/6.0);
    let button_width=crate::button::registry_action_width(ui,button_label,theme::ButtonRole::Standard,button_width);
    let has_button=rect.width()>button_width+2.0*inset+48.0
        && rect.height()>=theme::ACTION_STANDARD_HEIGHT;
    let button_x=rect.right()-inset-button_width;
    let text_right=if has_button{
        button_x-theme::SPACE_8
    }else{rect.right()-inset};
    let left=rect.left()+inset;
    // Only one visible line: badge, client name, exceptional terms.
    // Center it vertically alongside the standard change/search action.
    // Clip inside the existing card so short panes cannot overlap the source.
    let row=Rect::from_min_max(
        egui::pos2(left,rect.top()),
        egui::pos2(text_right,rect.bottom())
    ).intersect(rect);
    if row.width()>0.0&&row.height()>0.0{
        let mut x=row.left();
        if let Some(data)=summary.filter(|c|!c.tier.is_empty()){
            let badge=paint_client_tier_badge(
                ui,row,&data.tier_name,&data.tier
            );
            x=badge.right()+theme::SPACE_8;
        }
        if x<row.right(){
            let name=summary.map(|data|data.name.as_str())
                .filter(|value|!value.trim().is_empty()).unwrap_or(fallback);
            let terms=summary.map(|data|data.conditions.as_str()).unwrap_or("");
            let available=row.right()-x;
            let terms_galley=typography::client_table_metadata_galley(
                ui,terms,theme::text_ink(theme::TextRole::Metadata,theme::TextState::Normal)
            );
            let full=typography::management_table_cell_galley(
                ui,name,typography::ManagementTableCellRole::ClientName
            );
            let name_limit=client_card_name_limit(
                available,full.size().x,terms_galley.size().x,
                !terms.is_empty()
            );
            // Truncate the name only when genuinely necessary. Short names
            // occupy their measured width, not the whole flexible subcell:
            // the next condition starts directly after the visible name.
            let name_overflow=full.size().x>name_limit;
            let shown_galley=if name_overflow{
                let shown=fitted_client_name(ui,name,name_limit);
                typography::management_table_cell_galley(
                    ui,&shown,typography::ManagementTableCellRole::ClientName
                )
            }else{full};
            let name_width=shown_galley.size().x.min(name_limit);
            if name_width>0.0{
                let name_cell=Rect::from_min_max(
                    egui::pos2(x,row.top()),
                    egui::pos2(x+name_width,row.bottom())
                );
                paint_table_galley(ui,name_cell,x,shown_galley,theme::text_ink(theme::TextRole::Value,theme::TextState::Normal));
                overflow_region_tooltip(ui,name_cell,
                    ui.make_persistent_id("source-client-name-overflow"),name_overflow,name);
            }
            if !terms.is_empty(){
                let terms_x=x+name_width+theme::SPACE_8;
                if terms_x<row.right(){
                    let terms_cell=Rect::from_min_max(
                        egui::pos2(terms_x,row.top()),row.right_bottom()
                    );
                    let overflow=paint_table_galley(
                        ui,terms_cell,terms_x,terms_galley,theme::text_ink(theme::TextRole::Metadata,theme::TextState::Normal)
                    );
                    overflow_region_tooltip(ui,terms_cell,
                        ui.make_persistent_id("source-client-terms-overflow"),overflow,terms);
                }
            }
        }
    }
    if !has_button{return false;}
    let button_rect=Rect::from_min_size(
        egui::pos2(button_x,
            rect.center().y-theme::ACTION_STANDARD_HEIGHT/2.0),
        Vec2::new(button_width,theme::ACTION_STANDARD_HEIGHT)
    );
    let clip=button_rect.intersect(ui.clip_rect());
    ui.scope_builder(
        egui::UiBuilder::new()
            .id_salt("source-client-card-action")
            .aligned_max_rect(button_rect)
            .layout(Layout::right_to_left(Align::Center)),
        |buttons|{
            buttons.restrict_shared_clip(clip);
            let response=crate::button::action_with_min_width(
                buttons,button_label,theme::ButtonRole::Standard,
                editable,button_width
            );
            #[cfg(test)]
            crate::ui_test_support::record_control_response("source client action",&response,clip,None);
            response.clicked()
        }
    ).inner
}

/// Four client data columns. The visible index determines the alternating
/// background; the dedicated management_client_header owns header rendering.
pub fn management_row(
    ui:&mut Ui,row_id:&str,columns:[(&str,&str);4],tier:&str,visible_index:impl Into<ClientRowState>
) -> Response {
    management_row_with_tags(ui,row_id,columns,tier,visible_index,None)
}
pub(crate) struct ClientRowState{index:usize,selected:bool}
impl From<usize> for ClientRowState{
    fn from(index:usize)->Self{Self{index,selected:false}}
}
impl From<(usize,bool)> for ClientRowState{
    fn from((index,selected):(usize,bool))->Self{Self{index,selected}}
}
pub fn management_row_with_tags(
    ui:&mut Ui,row_id:&str,columns:[(&str,&str);4],tier:&str,visible_index:impl Into<ClientRowState>,
    tags:Option<&[String]>
) -> Response {
    let ClientRowState{index:visible_index,selected}=visible_index.into();
    let tag_width=if tags.is_some(){theme::MANAGEMENT_CLIENT_TAG_COLUMN_WIDTH}else{0.0};
    let width=ui.available_width().max(theme::MANAGEMENT_CLIENT_TABLE_MIN_WIDTH+tag_width);
    let base_width=width-tag_width;
    let (rect,response)=ui.shared_allocate_exact_size(
        Vec2::new(width,theme::MANAGEMENT_CLIENT_ROW_HEIGHT),Sense::click()
    );
    #[cfg(test)]
    crate::ui_test_support::record_highlight_target("client row",rect,ui.clip_rect());
    #[cfg(test)]
    crate::ui_test_support::record_control_response("client row",&response,ui.clip_rect(),None);
    let state=crate::highlight::States{selected,focused:response.has_focus(),hovered:response.hovered(),..Default::default()};
    let role=state.resolve();
    paint_management_row_surface(ui.painter(),rect,visible_index,selected,response.hovered());

    let mut x=rect.left();
    let column_widths=management_client_column_widths(base_width);
    for (i,(primary,secondary)) in columns.iter().enumerate() {
        let col_width=column_widths[i];
        let cell=Rect::from_min_max(
            egui::pos2(x+theme::SPACE_12,rect.top()),
            egui::pos2(x+col_width-theme::SPACE_12,rect.bottom())
        );
        // Every header and value shares the column's leading inset.
        // Only the exact field that exceeds its painted rectangle gets a tooltip.
        if i==3 {
            let badge=paint_client_tier_badge(
                ui,cell,primary,tier
            );
            let (_,ink)=client_tier_colors(tier);
            let badge_size=typography::client_table_metadata_galley(ui,primary,ink).size();
            overflow_region_tooltip(ui,badge,
                ui.make_persistent_id(("management-row-hover",row_id,i,0)),
                text_exceeds_rect(badge_size,badge.intersect(ui.clip_rect())),primary);
            if !secondary.is_empty(){
                let second=Rect::from_min_max(
                    egui::pos2((badge.right()+theme::SPACE_8).min(cell.right()),cell.top()),
                    cell.max
                );
                let galley=typography::client_table_metadata_galley(ui,secondary,theme::text_ink(theme::TextRole::Metadata,theme::TextState::Normal));
                let overflow=paint_table_galley(ui,second,second.left(),galley,theme::text_ink(theme::TextRole::Metadata,theme::TextState::Normal));
                overflow_region_tooltip(ui,second,
                    ui.make_persistent_id(("management-row-hover",row_id,i,1)),overflow,secondary);
            }
        }else{
            // A secondary contact is a separate field, not clipped primary text.
            let visible=if primary.is_empty(){secondary}else{primary};
            if !visible.is_empty(){
                let metadata=primary.is_empty() && i==0;
                let galley=if metadata{
                    typography::client_table_metadata_galley(ui,visible,theme::text_ink(theme::TextRole::Metadata,theme::TextState::Normal))
                }else{
                    typography::management_table_cell_galley(
                        ui,visible,if i==0{
                            typography::ManagementTableCellRole::ClientName
                        }else{
                            typography::ManagementTableCellRole::Text
                        }
                    )
                };
                let overflow=paint_table_galley(
                    ui,cell,cell.left(),galley,
                    if metadata{theme::text_ink(theme::TextRole::Metadata,theme::TextState::Normal)}else{theme::text_ink(theme::TextRole::Value,theme::TextState::Normal)}
                );
                overflow_region_tooltip(ui,cell,
                    ui.make_persistent_id(("management-row-hover",row_id,i,0)),overflow,visible);
            }
        }
        x+=col_width;
    }
    let mut edges=management_client_column_edges(rect.left(),base_width).to_vec();
    if let Some(tags)=tags{
        let cell=Rect::from_min_max(egui::pos2(x+theme::SPACE_12,rect.top()),
            egui::pos2(rect.right()-theme::SPACE_12,rect.bottom()));
        crate::table::paint_tag_blocks(ui,cell,tags,(row_id,"search-tags"));
        edges.push(rect.left()+base_width);
    }
    management_master_column_rules(ui,crate::table::body_column_region(rect),edges);
    paint_management_row_edge(ui,rect,role);
    crate::floating_notice::remember_response(ui.ctx(),&response);
    response
}

#[cfg(test)]
mod client_display_summary_tests{
    use super::*;
    use serde_json::json;
    #[test]
    fn source_client_action_frame_is_fully_visible_at_default_pane_width(){
        use crate::ui_test_support::{begin_component_geometry,finish_component_geometry,painted_text_rects,test_context};
        for scale in [1.0,1.25,1.5]{
            let ctx=test_context();
            ctx.set_pixels_per_point(scale);
            let screen=Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(416.0,250.0));
            let card=Rect::from_min_size(egui::pos2(20.0,30.0),Vec2::new(390.0,52.0));
            begin_component_geometry();
            let output=ctx.run(egui::RawInput{screen_rect:Some(screen),..Default::default()},|ctx|{
                egui::CentralPanel::default().show(ctx,|ui|{
                    reception_client_summary_card_editable(ui,card,false,None,"",true);
                });
            });
            let trace=finish_component_geometry(screen);
            let action=trace.iter().find(|sample|sample.role=="source client action").expect("actual button response");
            let epsilon=0.5/output.pixels_per_point;
            assert!(action.clip.expand(epsilon).contains_rect(action.rect),"button spills outside its slot at {scale}: {action:?}");
            assert!((card.right()-action.rect.right()-12.0).abs()<=epsilon);
            let visible=painted_text_rects(&output,"거래처 찾기");
            assert_eq!(visible.len(),1);
            assert!(visible[0].1.contains_rect(visible[0].0));
            assert!(output.shapes.iter().any(|paint|match &paint.shape{
                egui::Shape::Rect(frame) if frame.stroke.width>0.0=>
                    (frame.rect.center()-action.rect.center()).length()<=epsilon
                    && (frame.rect.size()-action.rect.size()).length()<=epsilon
                    && paint.clip_rect.expand(epsilon).contains_rect(frame.rect),
                _=>false,
            }),"full button frame not painted at {scale}");
        }
    }
    #[test]
    fn message_chooser_keeps_greeting_and_status_on_one_sixteen_point_line(){
        for width in [210.0,440.0]{
            let ctx=crate::ui_test_support::test_context();
            let mut bounds=Rect::NOTHING;
            let out=ctx.run(egui::RawInput{screen_rect:Some(Rect::from_min_size(egui::Pos2::ZERO,Vec2::new(width,190.0))),..Default::default()},|ctx|{
                egui::CentralPanel::default().show(ctx,|ui|{
                    bounds=message_chooser_row(ui,"대리발송","기본 인사말 사용",true).rect;
                });
            });
            assert_eq!(bounds.height(),theme::MANAGEMENT_CHOOSER_SINGLE_ROW_HEIGHT);
            let text=out.shapes.iter().find_map(|paint|match &paint.shape{
                egui::Shape::Text(text) if text.galley.text().starts_with("대리발송")=>Some(text),_=>None,
            }).expect("native message choice text");
            assert_eq!(text.galley.rows.len(),1);
            assert!(text.galley.job.sections.iter().all(|section|section.format.font_id.size==16.0));
            if width==440.0{assert!(!text.galley.elided);assert!(text.galley.text().contains("기본 인사말 사용"));}
        }
    }
    #[test]
    fn short_client_names_do_not_create_extra_space_before_conditions(){
        assert_eq!(client_card_name_limit(400.0,62.0,94.0,true),62.0);
        assert_eq!(client_card_name_limit(400.0,340.0,94.0,true),298.0);
        assert_eq!(client_card_name_limit(400.0,62.0,94.0,false),62.0);
        assert_eq!(client_card_name_limit(130.0,200.0,94.0,true),130.0);
    }
    #[test]
    fn shared_tier_and_default_conditions(){
        let data=json!({"name":"테스트 상사","tier":"semi",
            "payment":"PREPAID","defaultApplyVat":false,
            "shippingFeeExcluded":false,"active":true,
            "phone":"02-1111-2222","mobile":"010-1111-2222"});
        let summary=ClientDisplaySummary::from_client(&data);
        assert_eq!(summary.tier_name,"가격3");
        assert_eq!(summary.conditions,"");
        assert_eq!(summary.primary_phone(),"02-1111-2222");
        assert_eq!(summary.secondary_mobile(),"010-1111-2222");
    }
    #[test]
    fn extra_price_tiers_use_distinct_badge_palettes_by_id(){
        let slate=(Color32::from_rgb(51,72,95),Color32::from_rgb(196,219,247));
        let teal=(Color32::from_rgb(36,83,79),Color32::from_rgb(166,238,227));
        let settings=json!({"priceTiers":[{"id":"price4","name":"Renamed","active":true}]});
        let row=ClientDisplaySummary::from_client_with_settings(&json!({"tier":"price4"}),&settings);
        assert_eq!(row.tier,"price4");
        assert_eq!(row.tier_name,"Renamed");
        assert_eq!(client_tier_colors(&row.tier),slate);
        assert_eq!(client_tier_colors("price5"),teal);
        for id in ["wholesale","semi","retail","special",""]{
            assert_ne!(client_tier_colors(id).0,slate.0);
            assert_ne!(client_tier_colors(id).0,teal.0);
        }
        assert_eq!(client_tier_colors("unknown"),client_tier_colors(""));
    }
    #[test]
    fn exceptional_conditions_are_shared(){
        let data=json!({"payment":"POSTPAID","defaultApplyVat":true,
            "shippingFeeExcluded":true,"active":false});
        assert_eq!(client_exception_terms(&data),
            "후불 / 부가세 포함 / 운임 청구 제외 / 거래 중지");
    }
}
