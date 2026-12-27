//! BANDO HUB typography design system.
//! This module owns typeface, real regular/bold faces, role-based size,
//! tracking, line-height, contrast and numeric alignment. Panels, spacing,
//! colors and business decisions keep their existing owners.
//!
//! The wordmark has an explicit optical size and alignment. No font
//! binaries are bundled or redistributed.

use eframe::egui::{
    self, Color32, FontData, FontDefinitions, FontFamily, FontId, RichText, TextStyle,
};
use crate::theme::{text_ink, TextRole, TextState};
// Canonical font metrics are shared with theme geometry; no reverse import.
pub use crate::ui_tokens::{FONT_COMPACT_SECONDARY_TEXT,FONT_FREIGHT_SUMMARY_NUMBER,FONT_FREIGHT_SUMMARY_LABEL,FONT_PAGE_HEADING};

// Centered, full-pane native OCR blocking state in Reception.
pub const FONT_OCR_PROGRESS_TITLE: f32 = 28.0;
// Readable side-by-side OCR source verification. All reception source
// documents use this same 16pt size; general body text remains 14pt.
const FONT_OCR_REVIEW_TEXT: f32 = 16.0;
pub const FONT_RECEPTION_SOURCE_TEXT: f32 = FONT_OCR_REVIEW_TEXT;
/// Explicit source-document row pitch, independent of glyph/fallback metrics.
pub const RECEPTION_SOURCE_LINE_HEIGHT: f32 = 22.0;
// Recipient detail INPUT values share the 16pt reception source/OCR size.
// Form controls and labels share 16pt; prose retains its own role.
pub const FONT_RECEPTION_RECIPIENT_TEXT: f32 = FONT_OCR_REVIEW_TEXT;
// The source-linked item/quantity/amount and freight values share 16pt.
pub const FONT_RECEPTION_ITEM_TEXT: f32 = FONT_OCR_REVIEW_TEXT;
const FONT_MODAL_TITLE: f32 = 18.0;
const FONT_SECTION_HEADING: f32 = 16.0;
const FONT_SUBSECTION_HEADING: f32 = 14.0;
pub const FONT_BODY: f32 = 14.0;
// Repeating table titles, values and inline editors share one size.
const FONT_TABLE: f32 = 16.0;
pub const FONT_METADATA: f32 = 12.0;
pub const FONT_MAIN_NAV: f32 = 18.0;
/// Second-level management tabs remain full-size controls, visually
/// subordinate through position and neutral styling rather than tiny text.
pub const FONT_MANAGEMENT_TAB: f32 = 16.0;
/// Shared typography for labeled actions, dropdowns and date controls.
pub(crate) const FONT_CONTROL: f32 = 16.0;
pub(crate) const FONT_DATE_TOOL_GLYPH: f32 = 13.0;
const JOINED_SELECTOR_TYPE_SCALE:f32=crate::theme::JOINED_SELECTOR_OUTER_HEIGHT/34.0;
pub(crate) const FONT_JOINED_SELECTOR: f32 = FONT_CONTROL;
pub const WORKFLOW_VAT_FONT_SIZE:f32=10.0;
const INPUT_VERTICAL_PADDING:i8=2;
const INPUT_TEXT_OPTICAL_SHIFT_Y:i8=-1;

/// Business data typography is classified by semantic value, never by the
/// screen that happens to contain it. Monetary amounts and quantities use
/// Consolas (monospace) for stable columns. Dates and phone identifiers use
/// the regular proportional Korean UI family, matching normal source text.
/// Sizes follow the approved presentation context, not digit count.
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub enum DataValueKind { Money, Quantity, Date, Phone }
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub enum DataValueContext {
    Table, Control, Form, Reception, CompactCard, Summary,
    #[cfg(test)]
    CompactCaption,
    ReceptionTotal
}

/// Pixel-level optical correction for Consolas against Korean unit glyphs.
/// epaint::FontTweak changes only glyph placement, not line boxes, editor
/// carets, button positions or the fixed item-table column rectangles.
/// Consolas digits are optically aligned with Korean unit glyphs using
/// one shared font-level correction. The current calibrated value is +2.5pt.
/// This does not apply to proportional date/telephone text.
pub const DATA_NUMERIC_GLYPH_OFFSET_Y: f32 = 2.5;

pub fn data_value_font(kind:DataValueKind,context:DataValueContext)->FontId {
    let size=match context {
        DataValueContext::Table=>FONT_TABLE,
        DataValueContext::Control=>FONT_CONTROL,
        DataValueContext::CompactCard if kind==DataValueKind::Quantity=>FONT_TABLE,
        DataValueContext::Form=>FONT_CONTROL,
        DataValueContext::CompactCard=>FONT_BODY,
        DataValueContext::Reception=>FONT_RECEPTION_ITEM_TEXT,
        DataValueContext::Summary=>FONT_SECTION_HEADING,
        #[cfg(test)]
        DataValueContext::CompactCaption=>FONT_COMPACT_SECONDARY_TEXT,
        DataValueContext::ReceptionTotal=>18.0,
    };
    match kind {
        DataValueKind::Money|DataValueKind::Quantity=>FontId::monospace(size),
        DataValueKind::Date|DataValueKind::Phone=>FontId::proportional(size),
    }
}

/// A fixed numeric slot right-aligns even the unknown em dash; dates and
/// telephone identifiers are read from the left without numeric right-align.
/// One-line mixed text: preserve the existing 14pt/22pt body label
/// geometry while rendering only the monetary tail with Consolas.
/// Do not split the text into separate widgets: doing so adds egui spacing
/// and moves the following inline action button.
pub fn inline_body_values(parts:&[(&str,Option<DataValueKind>)])->egui::text::LayoutJob {
    inline_role_values(Role::Body,parts)
}

/// Metadata retains the caption line height and contrast while using the
/// same semantic numeric family as the body, not a second text renderer.
pub fn inline_metadata_values(parts:&[(&str,Option<DataValueKind>)])->egui::text::LayoutJob {
    inline_role_values(Role::Metadata,parts)
}

fn inline_role_values(role:Role,parts:&[(&str,Option<DataValueKind>)])->egui::text::LayoutJob {
    let body=spec(role);
    let regular=egui::TextFormat{
        font_id:FontId::proportional(body.size),
        color:text_ink(body.ink_role,TextState::Normal),
        line_height:Some(body.line),
        extra_letter_spacing:body.tracking,
        ..Default::default()
    };
    let mut job=egui::text::LayoutJob::default();
    for &(value,kind) in parts {
        let mut format=regular.clone();
        if let Some(kind)=kind {
            format.font_id=data_value_font(kind,DataValueContext::Form);
            format.font_id.size=body.size;
        }
        job.append(value,0.0,format);
    }
    job
}

/// Reuse explicitly tagged inline values in the dropdown's existing
/// trigger and options. Only color changes;
/// the numeric and proportional font families remain semantic.
pub fn dropdown_value_job(source:&egui::text::LayoutJob,color:Color32)
    ->egui::text::LayoutJob{
    let mut job=source.clone();
    job.wrap.max_width=f32::INFINITY;
    for section in &mut job.sections{
        section.format.color=color;
        section.format.font_id.size=FONT_CONTROL;
    }
    job
}

/// Shared count + optional won label. Keep zero distinct from missing,
/// and never put units or unconfirmed placeholders in the numeric font.
pub fn inline_quantity_amount(
    prefix:&str,count:usize,between:&str,amount:Option<i64>,missing:&str,metadata:bool
)->egui::text::LayoutJob{
    let count=count.to_string();
    let amount=amount.map(crate::display_format::display_won);
    let (value,kind,unit)=match amount.as_deref(){
        Some(value)=>(value.strip_suffix("원").unwrap_or(value),Some(DataValueKind::Money),"원"),
        None=>(missing,None,""),
    };
    let parts=[
        (prefix,None),(&count,Some(DataValueKind::Quantity)),
        (between,None),(value,kind),(unit,None)
    ];
    let mut job=if metadata{inline_metadata_values(&parts)}else{inline_body_values(&parts)};
    if amount.is_none(){
        let start=prefix.len()+count.len()+between.len();
        for section in &mut job.sections{
            if section.byte_range.start>=start{
                section.format.color=text_ink(TextRole::Value,TextState::Unconfirmed);
            }
        }
    }
    job
}

pub fn inline_body_money(prefix:&str,amount:&str)->egui::text::LayoutJob {
    inline_body_values(&[
        (prefix,None),(amount,Some(DataValueKind::Money))
    ])
}

pub fn data_value_align(kind:DataValueKind)->egui::Align {
    match kind {
        DataValueKind::Money|DataValueKind::Quantity=>egui::Align::RIGHT,
        DataValueKind::Date|DataValueKind::Phone=>egui::Align::LEFT,
    }
}

pub fn data_value_text(
    value:&str,kind:DataValueKind,context:DataValueContext
)->RichText {
    data_value_text_with_state(value,kind,context,TextState::Normal)
}

pub fn data_value_text_with_state(
    value:&str,kind:DataValueKind,context:DataValueContext,state:TextState
)->RichText{
    let role=TextRole::Value;
    RichText::new(value).font(data_value_font(kind,context)).color(text_ink(role,state))
}

/// Typography uses a fixed font baseline, not the bounding box of each word.
const FORM_INPUT_OPTICAL_SHIFT_Y: i8 = INPUT_TEXT_OPTICAL_SHIFT_Y;

/// Single-line baseline of the shaped text. It is a font metric, independent
/// of whether the string contains short letters, capitals or descenders.
pub(crate) fn control_galley_baseline(galley:&egui::Galley)->f32{
    galley.rows.first().and_then(|row|row.glyphs.first().map(|glyph|row.pos.y+glyph.pos.y))
        .unwrap_or(galley.size().y*0.5)
}
fn font_baseline_in_centered_line(ui:&egui::Ui,font:FontId)->f32{
    // Fixed reference: never depend on the current input or layout a password.
    let galley=ui.fonts_mut(|fonts|fonts.layout_job(
        egui::text::LayoutJob::simple_singleline("Ag09".to_owned(),font,Color32::PLACEHOLDER)
    ));
    control_galley_baseline(&galley)-galley.size().y*0.5
}
pub fn control_text_baseline_y(ui:&egui::Ui,row_height:f32,galley:&egui::Galley)->f32{
    let size=galley.job.sections.first().map_or(FONT_CONTROL,|section|section.format.font_id.size);
    row_height*0.5+font_baseline_in_centered_line(ui,FontId::proportional(size))
        +f32::from(FORM_INPUT_OPTICAL_SHIFT_Y)-control_galley_baseline(galley)
}
/// All text editors share average vertical padding; horizontal inset and
/// optical adjustment are explicit roles, not independent calculations.
fn input_text_margin(horizontal:i8,optical_shift:i8)->egui::Margin{
    egui::Margin{
        left:horizontal,right:horizontal,
        top:INPUT_VERTICAL_PADDING+optical_shift,
        bottom:INPUT_VERTICAL_PADDING-optical_shift,
    }
}
/// Exact-rectangle worksheet cells retain their existing symmetric padding.
pub fn reception_cell_text_margin()->egui::Margin{
    input_text_margin(crate::ui_tokens::SPACE_8 as i8,0)
}
pub fn form_input_text_margin()->egui::Margin{
    input_text_margin(crate::ui_tokens::SPACE_8 as i8,FORM_INPUT_OPTICAL_SHIFT_Y)
}
/// Only the font role determines native padding; the input's content cannot
/// move its baseline, caret or selection, even during IME composition.
pub(crate) fn form_input_margin_for_font(
    ui:&egui::Ui,font:FontId,mut margin:egui::Margin
)->egui::Margin{
    let offset=font_baseline_in_centered_line(ui,input_control_font())
        +f32::from(FORM_INPUT_OPTICAL_SHIFT_Y)-font_baseline_in_centered_line(ui,font);
    let padding=(i16::from(margin.top)+i16::from(margin.bottom))/2;
    let shift=offset.round().clamp(-8.0,8.0) as i16;
    margin.top=(padding+shift) as i8;
    margin.bottom=(padding-shift) as i8;
    margin
}
/// Keep the existing content-column text anchor after including half-gaps.
pub(crate) fn registry_input_text_margin(leading:i8,trailing:i8)->egui::Margin{
    let mut margin=input_text_margin(crate::ui_tokens::SPACE_8 as i8,0);
    margin.left+=leading;
    margin.right+=trailing;
    margin
}

/// Match the real date face at the current scale, not the old 14pt offset.
/// The native editor, caret and selection all move together inside one slot.
pub(crate) fn management_date_text_margin(ctx:&egui::Context)->egui::Margin {
    let galley=ctx.fonts_mut(|fonts|{
        fonts.layout_no_wrap("2026-12-21".to_owned(),date_control_font(),Color32::PLACEHOLDER)
    });
    let optical=galley.size()*0.5-galley.mesh_bounds.center().to_vec2();
    let x=optical.x.round().clamp(-1.0,1.0) as i8;
    let y=optical.y.round().clamp(-2.0,2.0) as i8;
    let mut margin=input_text_margin(INPUT_VERTICAL_PADDING,y);
    margin.left+=x;
    margin.right-=x;
    margin
}

// Shared line boxes used for balanced reception guidance geometry.
const SUBSECTION_LINE_HEIGHT: f32 = 21.0;
pub const METADATA_LINE_HEIGHT: f32 = 18.0;

const EMPHASIS_FAMILY: &str = "bando-ui-emphasis";

#[derive(Clone, Copy)]
enum Weight {
    Regular,
    Emphasis,
    #[cfg(test)]
    Monospace,
}

/// Font-size alone is not a hierarchy: line-height, tracking, contrast and
/// face weight are designed together. The values fit the existing fixed
/// 38pt section header, 36pt input and 34/38pt button heights.
#[derive(Clone, Copy)]
struct TypeSpec {
    size: f32,
    line: f32,
    tracking: f32,
    ink_role: TextRole,
    weight: Weight,
}

#[derive(Clone, Copy)]
enum Role {
    Page,
    ModalTitle,
    Navigation,
    NavigationActive,
    Section,
    StructuralSection,
    Subsection,
    Body,
    FieldLabel,
    Metadata,
    #[cfg(test)]
    SummaryValue,
    Status,
}

fn spec(role: Role) -> TypeSpec {
    match role {
        Role::Page => TypeSpec {
            size: FONT_PAGE_HEADING, line: 28.0, tracking: -0.30,
            ink_role: TextRole::Heading, weight: Weight::Emphasis,
        },
        Role::ModalTitle => TypeSpec {
            size: FONT_MODAL_TITLE, line: 24.0, tracking: -0.10,
            ink_role: TextRole::Heading, weight: Weight::Emphasis,
        },
        Role::Navigation => TypeSpec {
            size: FONT_MAIN_NAV, line: 23.0, tracking: -0.16,
            ink_role: TextRole::Label, weight: Weight::Regular,
        },
        Role::NavigationActive => TypeSpec {
            size: FONT_MAIN_NAV, line: 23.0, tracking: -0.16,
            ink_role: TextRole::Value, weight: Weight::Emphasis,
        },
        Role::Section => TypeSpec {
            size: FONT_SECTION_HEADING, line: 23.0, tracking: -0.20,
            ink_role: TextRole::Heading, weight: Weight::Emphasis,
        },
        Role::StructuralSection => TypeSpec {
            size: 18.0, line: 23.0, tracking: -0.20,
            ink_role: TextRole::Heading, weight: Weight::Emphasis,
        },
        Role::Subsection => TypeSpec {
            size: FONT_SUBSECTION_HEADING, line: SUBSECTION_LINE_HEIGHT, tracking: -0.10,
            ink_role: TextRole::Heading, weight: Weight::Emphasis,
        },
        Role::Body => TypeSpec {
            size: FONT_BODY, line: 22.0, tracking: 0.0,
            ink_role: TextRole::Value, weight: Weight::Regular,
        },
        Role::FieldLabel => TypeSpec {
            size: FONT_CONTROL, line: 22.0, tracking: 0.0,
            ink_role: TextRole::Label, weight: Weight::Emphasis,
        },
        Role::Metadata => TypeSpec {
            size: FONT_METADATA, line: METADATA_LINE_HEIGHT, tracking: 0.0,
            ink_role: TextRole::Metadata, weight: Weight::Regular,
        },
        #[cfg(test)]
        Role::SummaryValue => TypeSpec {
            size: FONT_SECTION_HEADING, line: 23.0, tracking: 0.0,
            ink_role: TextRole::Value, weight: Weight::Monospace,
        },
        Role::Status => TypeSpec {
            size: FONT_COMPACT_SECONDARY_TEXT, line: 20.0, tracking: 0.0,
            ink_role: TextRole::Value, weight: Weight::Emphasis,
        },
    }
}

fn render(text: &str, role: Role) -> RichText {
    render_with_state(text,role,TextState::Normal)
}

fn render_with_state(text:&str,role:Role,state:TextState)->RichText{
    let role = spec(role);
    let rich = RichText::new(text)
        .size(role.size)
        .line_height(Some(role.line))
        .extra_letter_spacing(role.tracking)
        .color(text_ink(role.ink_role,state));
    match role.weight {
        Weight::Regular => rich,
        Weight::Emphasis => rich.family(FontFamily::Name(EMPHASIS_FAMILY.into())).strong(),
        #[cfg(test)]
        Weight::Monospace => rich.family(FontFamily::Monospace),
    }
}

pub fn page_heading(text: &str) -> RichText { render(text, Role::Page) }
pub fn modal_title(text: &str) -> RichText { render(text, Role::ModalTitle) }
pub fn section_heading(text: &str) -> RichText { render(text, Role::Section) }
/// Structural headings are rendered only by the shared section title owner.
/// Data emphasis and existing card headings retain the 16pt Section role.
pub(crate) fn structural_section_heading(text: &str) -> RichText { render(text, Role::StructuralSection) }

pub fn subsection_heading(text: &str) -> RichText { render(text, Role::Subsection) }
/// Working-order dealer title: 16pt emphasized section-heading face.
/// Paint into the fixed text slot; never let its natural width reposition the
/// neighboring signal block or management controls.
pub fn workflow_dealer_galley(
    ui:&egui::Ui,text:&str
)->std::sync::Arc<egui::Galley>{
    let role=spec(Role::Section);
    let format=egui::TextFormat {
        font_id:FontId::new(
            role.size,FontFamily::Name(EMPHASIS_FAMILY.into())
        ),
        color:text_ink(TextRole::Value,TextState::Normal),
        extra_letter_spacing:0.0,
        line_height:Some(role.line),
        ..Default::default()
    };
    ui.fonts_mut(|fonts|fonts.layout_job(
        egui::text::LayoutJob::single_section(text.to_owned(),format)
    ))
}

pub(crate) fn input_control_font()->FontId{FontId::proportional(FONT_CONTROL)}

pub(crate) fn form_control_label(text:&str)->RichText{RichText::new(text).size(FONT_CONTROL)}

pub(crate) fn interview_heading(text:&str)->RichText{
    render(text,Role::Subsection).size(FONT_CONTROL)
}

pub(crate) fn interview_hint(text:&str)->RichText{
    render(text,Role::Metadata).size(FONT_CONTROL).line_height(Some(22.0))
}

pub(crate) fn input_placeholder_ink(text:&str,ink:Color32)->RichText{
    RichText::new(text).color(ink)
}

pub fn body(text: &str) -> RichText { render(text, Role::Body) }
/// Readable prose for modal warnings and summaries without enlarging page body text.
pub(crate) fn dialog_body(text:&str)->RichText{
    body(text).size(FONT_CONTROL)
}

pub(crate) fn date_control_font()->FontId{
    data_value_font(DataValueKind::Date,DataValueContext::Control)
}
pub(crate) fn calendar_selector_label(text:&str,ink:Color32,bold:bool)->RichText{
    action_label(text,FONT_CONTROL,bold,ink)
}

/// Calendar day buttons use the control face, with smaller annotations.
pub(crate) fn calendar_day_label(day:&str,today:bool,holiday:Option<&str>,ink:Color32,width:f32)->egui::text::LayoutJob{
    let mut job=inline_body_values(&[(day,None)]);
    for section in &mut job.sections{
        section.format.color=ink;
        section.format.font_id=date_control_font();
    }
    let caption=egui::TextFormat{
        font_id:FontId::proportional(11.0),color:ink,line_height:Some(14.0),
        ..Default::default()
    };
    if today{
        let mut today_caption=caption.clone();
        today_caption.color=crate::theme::ReviewTone::Complete.text_color();
        job.append("\n오늘",0.0,today_caption);
    }
    if let Some(name)=holiday{
        job.append("\n",0.0,caption.clone());
        job.append(name,0.0,caption);
    }
    job.halign=egui::Align::Center;
    job.wrap.max_width=width;
    job.wrap.max_rows=4;
    job.wrap.break_anywhere=true;
    job
}

/// Retain body typography while resolving the independently supplied state.
pub fn body_with_state(text:&str,state:TextState)->RichText{
    render_with_state(text,Role::Body,state)
}

pub fn caption_with_state(text:&str,state:TextState)->RichText{
    render_with_state(text,Role::Metadata,state)
}
pub fn field_label(text: &str) -> RichText { render(text, Role::FieldLabel) }

/// Shared field-label typography; the form owner positions the measured galley.
/// A fixed-width egui Label can otherwise center its glyphs inside the
/// recipient label column, making short labels drift toward the input.
pub fn field_label_galley(
    ui: &egui::Ui, text: &str
) -> std::sync::Arc<egui::Galley> {
    field_label_galley_at(ui.ctx(),text)
}
pub(crate) fn field_label_galley_at(ctx:&egui::Context,text:&str)->std::sync::Arc<egui::Galley>{
    let role=Role::FieldLabel;
    let font=FontId::new(spec(role).size,FontFamily::Name(EMPHASIS_FAMILY.into()));
    let ink=text_ink(spec(role).ink_role,TextState::Normal);
    let format=measured_role_format(role,font,ink);
    ctx.fonts_mut(|fonts|fonts.layout_job(egui::text::LayoutJob::single_section(text.to_owned(),format)))
}
pub fn caption(text: &str) -> RichText { render(text, Role::Metadata) }

/// Measured role text shares the same tracking and line box for regular,
/// emphasized, wrapped and numeric galleys. Font family and color remain
/// explicit semantic choices at each caller.
fn measured_role_format(role:Role,font_id:FontId,color:Color32)->egui::TextFormat{
    let style=spec(role);
    egui::TextFormat{
        font_id,color,
        extra_letter_spacing:style.tracking,
        line_height:Some(style.line),
        ..Default::default()
    }
}

// Native editable cells use the same measured Body line and font as painted
// table cells. Keep widget ink, caret, selection and horizontal scroll native.
pub(crate) fn registry_input_galley(
    ui:&egui::Ui,text:&dyn egui::TextBuffer,_wrap_width:f32
)->std::sync::Arc<egui::Galley>{
    let format=measured_role_format(Role::Body,FontId::proportional(FONT_TABLE),Color32::PLACEHOLDER);
    let mut job=egui::text::LayoutJob::single_section(text.as_str().to_owned(),format);
    job.break_on_newline=false;
    ui.fonts_mut(|fonts|fonts.layout_job(job))
}

/// Measured text for tightly packed client directory rows. Unlike egui
/// labels inside fixed subcells, a galley can be painted at the exact same
/// left coordinate as the column header without implicit centering.
fn client_table_galley(
    ui: &egui::Ui, text: &str, role: Role, emphasis: bool, color: Color32,
) -> std::sync::Arc<egui::Galley> {
    measured_text_galley(ui,text,role,spec(role).size,emphasis,color)
}
fn measured_text_galley(
    ui:&egui::Ui,text:&str,role:Role,size:f32,emphasis:bool,color:Color32
)->std::sync::Arc<egui::Galley>{
    let font_family=if emphasis {
        FontFamily::Name(EMPHASIS_FAMILY.into())
    } else {
        FontFamily::Proportional
    };
    let format=measured_role_format(role,FontId::new(size,font_family),color);
    ui.fonts_mut(|fonts|fonts.layout_job(
        egui::text::LayoutJob::single_section(text.to_owned(),format)
    ))
}
/// A labeled selection shares the same 16pt type in the trigger and menu.
pub fn management_control_text_galley(
    ui:&egui::Ui,text:&str,color:Color32
)->std::sync::Arc<egui::Galley>{
    measured_text_galley(ui,text,Role::Body,FONT_CONTROL,false,color)
}
pub(crate) fn management_question_text_galley(ui:&egui::Ui,text:&str,color:Color32)->std::sync::Arc<egui::Galley>{
    measured_text_galley(ui,text,Role::Body,FONT_CONTROL,true,color)
}
pub fn client_table_metadata_galley(
    ui: &egui::Ui, text: &str, color: Color32,
) -> std::sync::Arc<egui::Galley> {
    client_table_galley(ui,text,Role::Metadata,false,color)
}

/// Freight Assignment and other approved management tables share
/// a 16pt emphasized header. Header width and baseline are measured from
/// the same typography role, not screen-local font overrides.
pub fn management_table_header_galley(
    ui: &egui::Ui, text: &str
) -> std::sync::Arc<egui::Galley> {
    measured_text_galley(ui,text,Role::Body,FONT_TABLE,true,text_ink(TextRole::Label,TextState::Normal))
}

/// Semantic contrast for cells of *repeating management-table rows*.
///
/// Every data cell, INCLUDING billed row totals and other row-level totals,
/// uses the same 16pt Regular face. "Total" is not a reason for bold inside
/// a repeated table. Table headers and standalone KPI/summary cards own
/// their separate emphasis roles and are not rendered by this function.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ManagementTableCellRole {
    ProductName,
    ClientName,
    Text,
    Option,
    Quantity,
    Money,
    RowTotal,
    Category,
    Description,
    Status,
    Muted,
}

impl ManagementTableCellRole {
    // Never promote repeated-row data to a bold font. This intentionally
    // has no per-role branch: emphasis belongs to headers/KPI components.
    const fn emphasized(self) -> bool { false }
}

#[cfg(test)]
fn management_table_cell_color(role:ManagementTableCellRole)->Color32 {
    management_table_cell_color_with_state(role,TextState::Normal)
}

pub fn management_table_cell_color_with_state(role:ManagementTableCellRole,state:TextState)->Color32{
    let ink_role=match role {
        ManagementTableCellRole::ProductName
        | ManagementTableCellRole::ClientName
        | ManagementTableCellRole::Text
        | ManagementTableCellRole::Option
        | ManagementTableCellRole::Money
        | ManagementTableCellRole::RowTotal
        | ManagementTableCellRole::Quantity => TextRole::Value,
        ManagementTableCellRole::Category
        | ManagementTableCellRole::Description
        | ManagementTableCellRole::Status => TextRole::Label,
        ManagementTableCellRole::Muted => TextRole::Metadata,
    };
    text_ink(ink_role,state)
}

pub fn management_table_cell_galley(
    ui:&egui::Ui,text:&str,role:ManagementTableCellRole
)->std::sync::Arc<egui::Galley>{
    management_table_cell_galley_with_state(ui,text,role,TextState::Normal)
}

pub fn management_table_cell_galley_with_state(
    ui:&egui::Ui,text:&str,role:ManagementTableCellRole,state:TextState
)->std::sync::Arc<egui::Galley>{
    let ink=management_table_cell_color_with_state(role,state);
    let numeric=match role {
        ManagementTableCellRole::Money|ManagementTableCellRole::RowTotal=>
            Some(DataValueKind::Money),
        ManagementTableCellRole::Quantity=>Some(DataValueKind::Quantity),
        _=>None,
    };
    if let Some(kind)=numeric {
        let format=measured_role_format(Role::Body,
            data_value_font(kind,DataValueContext::Table),ink);
        ui.fonts_mut(|fonts|fonts.layout_job(
            egui::text::LayoutJob::single_section(text.to_owned(),format)
        ))
    }else{
        measured_text_galley(ui,text,Role::Body,FONT_TABLE,role.emphasized(),ink)
    }
}

/// Repeated money cells use the same 16pt size as other table data.
/// Numeric content never inherits KPI bold styling.
pub fn management_table_money_font()->FontId {
    data_value_font(DataValueKind::Money,DataValueContext::Table)
}

/// Order-history shipment details use measured wrapping and an explicit ink.
pub fn freight_table_wrapped_galley_with_color(
    ui:&egui::Ui,text:&str,max_width:f32,color:Color32,
)->std::sync::Arc<egui::Galley>{
    let format=measured_role_format(Role::Body,FontId::proportional(FONT_TABLE),color);
    let mut job=egui::text::LayoutJob::single_section(text.to_owned(),format);
    job.wrap.max_width=max_width.max(1.0);
    job.wrap.break_anywhere=true;
    ui.fonts_mut(|fonts|fonts.layout_job(job))
}

/// Exact left-anchored category tree name glyphs. Do not place a Label in
/// a full-width allocation: egui may center its text inside that rectangle.
/// Tree text uses table-size type; group weight remains the hierarchy cue.
pub fn category_tree_name_galley(
    ui:&egui::Ui,text:&str,root:bool
)->std::sync::Arc<egui::Galley>{
    let role=if root{Role::Subsection}else{Role::Body};
    measured_text_galley(ui,text,role,FONT_TABLE,root,text_ink(TextRole::Value,TextState::Normal))
}

/// Visual-only breadcrumb shortening. The underlying category path and ID
/// stay complete; only the rendered label may drop ancestors from the LEFT.
/// Prefer keeping whole trailing category names and the final leaf intact.
/// If the leaf alone is wider than the cell, keep its trailing glyphs.
#[derive(Clone,Copy)]
pub enum CategoryPathFont { Control, Metadata, FreightTableCell, Subsection, Tree(bool) }

fn category_path_text_width(ui:&egui::Ui,text:&str,font:CategoryPathFont)->f32{
    // Freight paints muted ancestors and a regular secondary leaf.
    // Measure the same role-specific glyphs as the visible table cell,
    // otherwise the truncated path can end too early or clip its leaf.
    if matches!(font,CategoryPathFont::FreightTableCell){
        let (prefix,leaf)=match text.rfind('>'){
            Some(index) if !text[index+1..].trim().is_empty() =>
                text.split_at(index+1),
            _=>("",text),
        };
        return management_table_cell_galley(
            ui,prefix,ManagementTableCellRole::Muted
        ).size().x + management_table_cell_galley(
            ui,leaf,ManagementTableCellRole::Category
        ).size().x;
    }
    if let CategoryPathFont::Tree(root)=font{return category_tree_name_galley(ui,text,root).size().x;}
    if matches!(font,CategoryPathFont::Control){return management_control_text_galley(ui,text,text_ink(TextRole::Value,TextState::Normal)).size().x;}
    let (role,emphasized,color)=match font{
        CategoryPathFont::Metadata=>(Role::Metadata,false,text_ink(TextRole::Metadata,TextState::Normal)),
        CategoryPathFont::Control|CategoryPathFont::FreightTableCell|CategoryPathFont::Tree(_)=>unreachable!(),
        CategoryPathFont::Subsection=>(Role::Subsection,true,text_ink(TextRole::Value,TextState::Normal)),
    };
    client_table_galley(ui,text,role,emphasized,color).size().x
}

pub fn fit_category_path(
    ui:&egui::Ui,path:&str,max_width:f32,font:CategoryPathFont
)->String{
    if path.is_empty()||!max_width.is_finite()||max_width<=0.0{
        return String::new();
    }
    if category_path_text_width(ui,path,font)<=max_width{return path.to_owned();}
    let separator=if path.contains(" > "){" > "}
        else if path.contains(" / "){" / "}
        else if path.contains('>'){">"}
        else if path.contains('/') {"/"}else{""};
    if !separator.is_empty(){
        let parts=path.split(separator).map(str::trim).collect::<Vec<_>>();
        // Start with the leaf, then add increasingly many immediate parents.
        // Do not preserve the root at the expense of the destination.
        for start in (1..parts.len()).rev(){
            let candidate=format!("… > {}",parts[start..].join(" > "));
            if category_path_text_width(ui,&candidate,font)<=max_width{
                return candidate;
            }
        }
    }
    let leaf=if separator.is_empty(){path}
        else{path.rsplit(separator).next().unwrap_or(path).trim()};
    for (index,_) in leaf.char_indices(){
        let candidate=format!("…{}",&leaf[index..]);
        if category_path_text_width(ui,&candidate,font)<=max_width{
            return candidate;
        }
    }
    if category_path_text_width(ui,"…",font)<=max_width{"…".into()}
    else{String::new()}
}

/// Standalone freight metric number (e.g. 358). Keep the named bold
/// family, independent of the older small one-line SummaryValue role.
#[cfg(test)]
fn freight_summary_large_number_galley(
    ui: &egui::Ui, text: &str
) -> std::sync::Arc<egui::Galley> {
    freight_summary_large_number_galley_with_state(ui,text,TextState::Normal)
}

pub fn freight_summary_large_number_galley_with_state(
    ui:&egui::Ui,text:&str,state:TextState
)->std::sync::Arc<egui::Galley>{
    let format = egui::TextFormat {
        font_id: FontId::new(
            FONT_FREIGHT_SUMMARY_NUMBER,
            FontFamily::Name(EMPHASIS_FAMILY.into()),
        ),
        color: text_ink(TextRole::Value,state),
        line_height: Some(crate::ui_tokens::FREIGHT_SUMMARY_NUMBER_LINE_HEIGHT),
        ..Default::default()
    };
    ui.fonts_mut(|fonts| fonts.layout_job(
        egui::text::LayoutJob::single_section(text.to_owned(), format)
    ))
}

/// Compact label under the large number; both use independent centered rows.
pub fn freight_summary_small_label_galley(
    ui: &egui::Ui, text: &str
) -> std::sync::Arc<egui::Galley> {
    let format = egui::TextFormat {
        font_id: FontId::proportional(FONT_FREIGHT_SUMMARY_LABEL),
        color: text_ink(TextRole::Label,TextState::Normal),
        line_height: Some(crate::ui_tokens::FREIGHT_SUMMARY_LABEL_LINE_HEIGHT),
        ..Default::default()
    };
    ui.fonts_mut(|fonts| fonts.layout_job(
        egui::text::LayoutJob::single_section(text.to_owned(), format)
    ))
}

/// A missing product photo is ordinary body-size proportional text.
pub fn product_image_placeholder_font()->FontId{
    FontId::proportional(FONT_BODY)
}

/// OCR zoom and validation captions match the 16pt review text.
pub fn ocr_zoom_label(zoom:f32)->RichText{
    form_control_label(&format!("{:>3.0}%",zoom*100.0))
}

pub fn ocr_validation_hint(text:&str)->RichText{
    form_control_label(text).color(crate::theme::message_ink(crate::theme::MessageInkRole::Danger))
}

pub fn ocr_progress_title(text:&str)->RichText{
    RichText::new(text).size(FONT_OCR_PROGRESS_TITLE).strong().color(text_ink(TextRole::Value,TextState::Normal))
}

const FONT_FLOATING_NOTICE:f32=16.0;

/// Measurement and rendering share the same notice size and font family.
pub fn floating_notice_font()->FontId{
    FontId::proportional(FONT_FLOATING_NOTICE)
}

pub fn floating_notice_text(text:&str)->RichText{
    RichText::new(text).size(FONT_FLOATING_NOTICE).color(text_ink(TextRole::Value,TextState::Normal))
}

pub fn review_title(text:&str,tone:crate::theme::ReviewTone)->RichText{
    form_control_label(text).strong().color(tone.review_card_palette().2)
}
pub fn review_detail(text:&str,tone:crate::theme::ReviewTone)->RichText{
    use crate::theme::ReviewTone;
    let ink=match tone{
        ReviewTone::Action|ReviewTone::Info=>tone.review_card_palette().3,
        _=>tone.detail_color(),
    };
    form_control_label(text).color(ink)
}

#[cfg(test)]
mod extracted_text_role_tests{
    use super::*;

    #[test]
    fn extracted_painter_fonts_keep_existing_metrics(){
        assert_eq!(product_image_placeholder_font(),FontId::proportional(14.0));
        assert_eq!(floating_notice_font(),FontId::proportional(16.0));
        assert_eq!(FONT_OCR_PROGRESS_TITLE,28.0);
        assert_eq!(FONT_RECEPTION_SOURCE_TEXT,16.0);
        assert_eq!(DATA_NUMERIC_GLYPH_OFFSET_Y,2.5);
    }
}

pub fn status(text: &str, color: Color32) -> RichText {
    let display=if color==crate::theme::message_ink(crate::theme::MessageInkRole::Danger){
        crate::user_error::display("status",text)
    }else{std::borrow::Cow::Borrowed(text)};
    render(display.as_ref(), Role::Status).color(color)
}

/// Shared physical label metrics for reception's joined selectors. State
/// changes only the ink, never the font, tracking or baseline.
pub(crate) fn joined_selector_label(text:&str,ink:Color32)->RichText{
    action_label(text,FONT_JOINED_SELECTOR,false,ink)
        .line_height(Some(20.0*JOINED_SELECTOR_TYPE_SCALE))
}

/// One button-text policy: selected tabs and high-priority actions are bold;
/// low-priority/inactive actions remain regular. Color belongs to the theme.
pub fn action_label(text: &str, size: f32, selected: bool, color: Color32) -> RichText {
    let role = if size >= FONT_MAIN_NAV {
        if selected { Role::NavigationActive } else { Role::Navigation }
    } else {
        Role::Body
    };
    let (height, tracking) = if size >= FONT_MAIN_NAV {
        (23.0, -0.16)
    } else if size >= FONT_CONTROL {
        (20.0, -0.10)
    } else {
        (19.0, 0.0)
    };
    let mut rich = render(text, role)
        .size(size)
        .line_height(Some(height))
        .extra_letter_spacing(tracking)
        .color(color);
    if selected && size < FONT_MAIN_NAV {
        rich = rich.family(FontFamily::Name(EMPHASIS_FAMILY.into())).strong();
    }
    rich
}

fn installed_font_candidates(windows:&[&str],other:&[&str])->Vec<std::path::PathBuf>{
    use std::path::PathBuf;
    let mut paths=Vec::new();
    #[cfg(windows)]
    {
        // Query the actual Windows directory rather than assuming the C drive.
        #[link(name="kernel32")]
        unsafe extern "system"{fn GetWindowsDirectoryW(buffer:*mut u16,size:u32)->u32;}
        use std::os::windows::ffi::OsStringExt;
        let mut buffer=vec![0u16;32768];
        let len=unsafe{GetWindowsDirectoryW(buffer.as_mut_ptr(),buffer.len() as u32)} as usize;
        if len>0&&len<buffer.len(){
            let root=PathBuf::from(std::ffi::OsString::from_wide(&buffer[..len])).join("Fonts");
            paths.extend(windows.iter().map(|name|root.join(name)));
        }
    }
    #[cfg(not(windows))]
    let _=windows;
    paths.extend(other.iter().map(|path|PathBuf::from(*path)));
    paths
}

/// Install real regular/bold installed faces, not only simulated boldness.
/// If the bold file is unavailable, the named emphasis family explicitly
/// falls back to proportional fonts and text retains a strong semantic role.
pub fn install(ctx: &egui::Context) {
    let mut style = (*ctx.style()).clone();
    style.text_styles.insert(TextStyle::Heading, FontId::proportional(FONT_PAGE_HEADING));
    style.text_styles.insert(TextStyle::Body, FontId::proportional(FONT_BODY));
    style.text_styles.insert(TextStyle::Button, FontId::proportional(FONT_CONTROL));
    style.text_styles.insert(TextStyle::Small, FontId::proportional(FONT_METADATA));
    ctx.set_style(style);

    let normal_candidates=installed_font_candidates(&["malgun.ttf"],&[
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/System/Library/Fonts/AppleSDGothicNeo.ttc",
    ]);
    let bold_candidates=installed_font_candidates(&["malgunbd.ttf"],&[
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Bold.ttc",
    ]);

    let mut fonts = FontDefinitions::default();
    let mut regular_name = None;
    if let Some((path, bytes)) = normal_candidates.iter()
        .find_map(|path| std::fs::read(path).ok().map(|bytes| (path.clone(), bytes)))
    {
        let key = "bando-ui-regular";
        fonts.font_data.insert(key.into(), FontData::from_owned(bytes).into());
        fonts.families.entry(FontFamily::Proportional).or_default()
            .insert(0, key.into());
        fonts.families.entry(FontFamily::Monospace).or_default()
            .push(key.into());
        regular_name = Some(path);
    }

    let bold = bold_candidates.iter()
        .find_map(|path| std::fs::read(path).ok().map(|bytes| (path.clone(), bytes)));
    let mut emphasis_fonts = Vec::new();
    if let Some((_, bytes)) = &bold {
        let key = "bando-ui-bold";
        fonts.font_data.insert(key.into(), FontData::from_owned(bytes.clone()).into());
        emphasis_fonts.push(key.into());
    }
    // Always register this family, including when neither system face exists.
    emphasis_fonts.extend(
        fonts.families.get(&FontFamily::Proportional)
            .cloned().unwrap_or_default()
    );
    fonts.families.insert(
        FontFamily::Name(EMPHASIS_FAMILY.into()), emphasis_fonts,
    );

    // Keep Windows Consolas ahead of the egui monospace fallback for
    // quantities and numeric totals. Korean glyphs still fall back to
    // the regular UI face in the existing monospace family.
    let numeric_candidates=installed_font_candidates(&["consola.ttf"],&[
        "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
    ]);
    let numeric = numeric_candidates.iter()
        .find_map(|path| std::fs::read(path).ok().map(|bytes| (path.clone(), bytes)));
    if let Some((_, bytes)) = &numeric {
        let key = "bando-numeric-mono";
        // Tune glyphs at the font level. A visual offset leaves row geometry
        // and selection/caret placement intact across money, quantity, date,
        // phone and compact workflow cards.
        let adjusted=FontData::from_owned(bytes.clone()).tweak(egui::FontTweak {
            y_offset: DATA_NUMERIC_GLYPH_OFFSET_Y,
            ..Default::default()
        });
        fonts.font_data.insert(key.into(), adjusted.into());
        fonts.families.entry(FontFamily::Monospace).or_default().insert(0, key.into());
    }
    ctx.set_fonts(fonts);

    match regular_name {
        Some(path) => eprintln!("[Asterism] UI typeface: {}",path.display()),
        None => eprintln!("[Asterism] UI typeface fallback: egui default"),
    }
    if bold.is_none() {
        eprintln!("[Asterism] Emphasis face: system bold unavailable; fallback in use");
    }
    match numeric {
        Some((path, _)) => eprintln!("[Asterism] Numeric face: {}",path.display()),
        None => eprintln!("[Asterism] Numeric face: egui monospace fallback"),
    }
}

#[cfg(test)]
mod shared_category_path_font_fit_tests {
    use super::*;
    #[test]
    fn control_category_path_fits_the_actual_16pt_painted_width() {
        let ctx=crate::ui_test_support::test_context();
        let path="\u{bd84}\u{b958} \u{ac80}\u{c218} > \u{c544}\u{c8fc} \u{ae34} \u{d14c}\u{c2a4}\u{d2b8} \u{bd84}\u{b958} > \u{c0c1}\u{d488}";
        let _=ctx.run(egui::RawInput{screen_rect:Some(egui::Rect::from_min_size(egui::Pos2::ZERO,egui::vec2(1000.0,600.0))),..Default::default()},|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                let ink=crate::theme::text_ink(crate::theme::TextRole::Value,crate::theme::TextState::Normal);
                for width in [40.0,70.0,100.0,140.0,180.0,240.0,600.0]{
                    let shown=fit_category_path(ui,&path,width,CategoryPathFont::Control);
                    let painted=management_control_text_galley(ui,&shown,ink);
                    assert_eq!(painted.job.sections[0].format.font_id.size,16.0);
                    assert!(painted.size().x<=width+0.5,"painted category path exceeds {width}: {:?}",painted.size());
                    let tree=category_tree_name_galley(ui,&shown,false);
                    assert!(tree.size().x<=width+0.5,"painted category breadcrumb exceeds {width}");
                }
            });
        });
    }
}

#[cfg(test)]
mod form_baseline_geometry_tests {
    use super::*;
    #[test]
    fn form_label_centers_in_shared_36pt_control_without_changing_size(){
        let margin=form_input_text_margin();
        assert_eq!(margin.top,1);
        assert_eq!(margin.bottom,3);
        assert_eq!(margin.left,margin.right);
        assert_eq!(margin.top+margin.bottom,4);
        // Data-table numeric alignment is independent of form input centering.
        assert_eq!(DATA_NUMERIC_GLYPH_OFFSET_Y,2.5);
    }
}
#[cfg(test)]
mod management_table_type_roles_tests {
    use super::*;
    #[test]
    fn semantic_data_roles_keep_only_money_and_quantity_monospace(){
        for context in [
            DataValueContext::Table,DataValueContext::Control,DataValueContext::Form,
            DataValueContext::Reception,DataValueContext::CompactCard,
            DataValueContext::Summary,DataValueContext::CompactCaption,
            DataValueContext::ReceptionTotal
        ] {
            let size=match context {
                DataValueContext::Table|DataValueContext::Control=>16.0,
                DataValueContext::Form=>FONT_CONTROL,
                DataValueContext::CompactCard=>FONT_BODY,
                DataValueContext::Reception=>FONT_RECEPTION_RECIPIENT_TEXT,
                DataValueContext::Summary=>FONT_SECTION_HEADING,
                DataValueContext::CompactCaption=>FONT_COMPACT_SECONDARY_TEXT,
                DataValueContext::ReceptionTotal=>18.0,
            };
            for kind in [
                DataValueKind::Money,DataValueKind::Quantity,
                DataValueKind::Date,DataValueKind::Phone
            ] {
                let expected=match kind {
                    DataValueKind::Quantity if context==DataValueContext::CompactCard=>FontId::monospace(16.0),
                    DataValueKind::Money|DataValueKind::Quantity=>FontId::monospace(size),
                    DataValueKind::Date|DataValueKind::Phone=>FontId::proportional(size),
                };
                assert_eq!(data_value_font(kind,context),expected,
                    "{kind:?} in {context:?} selected the wrong font family");
            }
        }
        assert_eq!(data_value_align(DataValueKind::Money),egui::Align::RIGHT);
        assert_eq!(data_value_align(DataValueKind::Quantity),egui::Align::RIGHT);
        assert_eq!(data_value_align(DataValueKind::Date),egui::Align::LEFT);
        assert_eq!(data_value_align(DataValueKind::Phone),egui::Align::LEFT);
        assert_eq!(DATA_NUMERIC_GLYPH_OFFSET_Y,2.5);
        assert_eq!(management_table_money_font(),
            data_value_font(DataValueKind::Money,DataValueContext::Table));
        assert_eq!(spec(Role::SummaryValue).weight as u8,
            Weight::Monospace as u8);
        assert_eq!(data_value_font(
            DataValueKind::Quantity,DataValueContext::CompactCaption
        ),FontId::monospace(FONT_COMPACT_SECONDARY_TEXT));
        // Phone and date in the reception context share the same font
        // identity as the name, address and source text fields.
        assert_eq!(data_value_font(
            DataValueKind::Phone,DataValueContext::Reception
        ),FontId::proportional(FONT_RECEPTION_RECIPIENT_TEXT));
        assert_eq!(data_value_font(
            DataValueKind::Date,DataValueContext::Form
        ),FontId::proportional(FONT_CONTROL));
    }

    #[test]
    fn inline_money_uses_two_fonts_in_one_body_height(){
        let job=inline_body_money("709 / ","2,000원");
        assert_eq!(job.sections.len(),2);
        assert_eq!(job.sections[0].format.font_id,FontId::proportional(FONT_BODY));
        assert_eq!(job.sections[1].format.font_id,FontId::monospace(FONT_BODY));
        assert_eq!(job.sections[0].format.line_height,Some(22.0));
        assert_eq!(job.sections[1].format.line_height,Some(22.0));
        assert_eq!(job.text,"709 / 2,000원");
        let mixed=inline_body_values(&[
            ("709 / 배송 ",None),("2",Some(DataValueKind::Quantity)),
            ("건 / ",None),("0",Some(DataValueKind::Money)),("원",None)
        ]);
        for ink in [egui::Color32::TRANSPARENT, egui::Color32::WHITE]{
            let rendered=dropdown_value_job(&mixed,ink);
            let size=16.0;
            assert_eq!(rendered.text,"709 / 배송 2건 / 0원");
            for (index,section) in rendered.sections.iter().enumerate(){
                let expected=if index==1 || index==3{FontId::monospace(size)}
                    else{FontId::proportional(size)};
                assert_eq!(section.format.font_id,expected);
                assert_eq!(section.format.color,ink);
                assert_eq!(section.format.line_height,Some(22.0));
            }
        }
    }

    #[test]
    fn quantity_amount_label_preserves_units_missing_zero_and_metadata(){
        for metadata in [false,true]{
            let size=if metadata{FONT_METADATA}else{FONT_BODY};
            for (amount,expected) in [(Some(73700),"73,700원"),(Some(0),"0원"),(None,"—")]{
                let job=inline_quantity_amount("709 / 배송 ",2,"건 / ",amount,"—",metadata);
                assert_eq!(job.text,format!("709 / 배송 2건 / {expected}"));
                assert_eq!(job.sections[0].format.font_id,FontId::proportional(size));
                assert_eq!(job.sections[1].format.font_id,FontId::monospace(size));
                assert_eq!(job.sections[2].format.font_id,FontId::proportional(size));
                assert_eq!(job.sections[3].format.font_id,if amount.is_some(){
                    FontId::monospace(size)
                }else{FontId::proportional(size)});
                if amount.is_some(){
                    assert_eq!(job.sections[4].format.font_id,FontId::proportional(size));
                }
            }
        }
    }

    #[test]
    fn mixed_item_name_quantity_and_price_preserve_one_label(){
        let job=inline_body_values(&[
            ("◆ 709 × ",None),
            ("30",Some(DataValueKind::Quantity)),
            (" / 단가 ",None),
            ("2,000원",Some(DataValueKind::Money)),
        ]);
        assert_eq!(job.sections.len(),4);
        assert_eq!(job.sections[0].format.font_id,FontId::proportional(FONT_BODY));
        assert_eq!(job.sections[1].format.font_id,FontId::monospace(FONT_BODY));
        assert_eq!(job.sections[2].format.font_id,FontId::proportional(FONT_BODY));
        assert_eq!(job.sections[3].format.font_id,FontId::monospace(FONT_BODY));
        assert!(job.sections.iter().all(|section|section.format.line_height==Some(22.0)));
        assert_eq!(job.text,"◆ 709 × 30 / 단가 2,000원");
    }

    #[test]
    fn management_numeric_cell_roles_use_semantic_faces_without_bold(){
        for role in [
            ManagementTableCellRole::Money,ManagementTableCellRole::Quantity,
            ManagementTableCellRole::RowTotal
        ] {
            assert!(!role.emphasized());
        }
        assert_eq!(
            data_value_font(DataValueKind::Money,DataValueContext::Table),
            FontId::monospace(16.0)
        );
        assert_eq!(management_table_money_font(),FontId::monospace(16.0));
    }

    #[test]
    fn table_and_selection_galleys_both_render_sixteen_without_changing_body_text(){
        let ctx=crate::ui_test_support::test_context();
        let _=ctx.run(Default::default(),|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                let row=management_table_cell_galley(ui,"팔렬고등학교",ManagementTableCellRole::Text);
                let money=management_table_cell_galley(ui,"999,999,999원",ManagementTableCellRole::Money);
                let quantity=management_table_cell_galley(ui,"30개",ManagementTableCellRole::Quantity);
                let header=management_table_header_galley(ui,"청구금액");
                let wrapped=freight_table_wrapped_galley_with_color(ui,"품목",150.0,Color32::WHITE);
                let edit="팔렬고등학교".to_owned();
                let inline=registry_input_galley(ui,&edit,160.0);
                for (galley,expected) in [
                    (row,FontId::proportional(16.0)),(money,FontId::monospace(16.0)),
                    (quantity,FontId::monospace(16.0)),(header,FontId::new(16.0,FontFamily::Name(EMPHASIS_FAMILY.into()))),
                    (wrapped,FontId::proportional(16.0)),(inline,FontId::proportional(16.0)),
                ]{
                    assert!(galley.job.sections.iter().all(|section|section.format.font_id==expected),"{:?}",galley.job);
                }
                let form=management_control_text_galley(ui,"폼",Color32::WHITE);
                assert_eq!(form.job.sections[0].format.font_id,FontId::proportional(16.0));
                assert_eq!(body_font(),FontId::proportional(14.0));
            });
        });
    }
    #[test]
    fn largest_nine_digit_amount_fits_the_product_table_at_sixteen(){
        let ctx=crate::ui_test_support::test_context();
        let shown="999,999,999";
        let out=ctx.run(Default::default(),|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                let width=crate::theme::PRODUCT_TABLE_PRICE_WIDTH;
                let (read,_)=ui.allocate_exact_size(egui::vec2(width,42.0),egui::Sense::hover());
                let (edit,_)=ui.allocate_exact_size(egui::vec2(width,42.0),egui::Sense::hover());
                let clip=ui.clip_rect();
                crate::table::worksheet_money_text(ui,read,"999,999,999원",TextState::Normal);
                let mut amount=shown.to_owned();
                crate::table::worksheet_money_cell(ui,"largest-price",edit,clip,true,|editor|{
                    crate::table::worksheet_money_field(editor,&mut amount)
                });
                assert_eq!(amount,shown);
            });
        });
        for caption in ["999,999,999원",shown,"원"]{
            let galleys=crate::ui_test_support::painted_text_rects(&out,caption);
            assert!(!galleys.is_empty(),"missing {caption}");
            assert!(galleys.iter().any(|(bounds,clip)|bounds.left()>=clip.left()-0.5&&bounds.right()<=clip.right()+0.5),
                "clipped {caption}: {galleys:?}");
        }
    }

    #[test]
    fn ordinary_table_data_never_uses_bold_face(){
        for role in [
            ManagementTableCellRole::ProductName,
            ManagementTableCellRole::ClientName,
            ManagementTableCellRole::Text,
            ManagementTableCellRole::Option,
            ManagementTableCellRole::Quantity,
            ManagementTableCellRole::Money,
            ManagementTableCellRole::RowTotal,
            ManagementTableCellRole::Category,
            ManagementTableCellRole::Description,
            ManagementTableCellRole::Status,
            ManagementTableCellRole::Muted,
        ] {
            assert!(!role.emphasized(),"{role:?} must remain Regular");
        }
        assert!(!ManagementTableCellRole::RowTotal.emphasized());
        assert_eq!(management_table_cell_color(ManagementTableCellRole::RowTotal),text_ink(TextRole::Value,TextState::Normal));
        assert_eq!(spec(Role::Body).size,FONT_BODY);
        assert_eq!(spec(Role::Body).weight as u8, Weight::Regular as u8);
    }
    #[test]
    fn billable_row_totals_are_not_kpi_totals_at_call_sites(){
        // The same billed amount can appear in an order row and in a
        // settlement row. Both are repeated data, not a standalone KPI.
        let history=include_str!("order_history_manager.rs");
        let settlement=include_str!("daily_settlement_manager.rs");
        let table=include_str!("table/mod.rs");
        let owner=table.split("fn history_amount_cell(").nth(1).unwrap()
            .split("fn history_detail_product_text(").next().unwrap();
        assert_eq!(history.matches("crate::table::history_amount_cell(").count(),1);
        assert!(history.contains("crate::table::history_amount_cell(ui,columns[4],area,&total,"));
        assert_eq!(owner.matches("ManagementTableCellRole::RowTotal").count(),1);
        assert!(owner.contains("let role=typography::ManagementTableCellRole::RowTotal;"));
        assert!(owner.contains("history_data_text_with_state(ui,cell,total,role,true,state);"));
        assert!(owner.contains("history_data_text_with_state(ui,upper,total,role,true,state);"));
        assert_eq!(settlement.matches("ManagementTableCellRole::RowTotal").count(),1);
        assert!(!ManagementTableCellRole::RowTotal.emphasized());
    }

    #[test]
    fn management_tables_do_not_reintroduce_bool_emphasis_renderers(){
        for (name,source) in [
            ("freight",include_str!("freight_manager.rs")),
            ("order-history",include_str!("order_history_manager.rs")),
            ("product",include_str!("product_manager.rs")),
            ("excel",include_str!("excel_manager.rs")),
            ("client",include_str!("client_manager.rs")),
            ("daily-settlement",include_str!("daily_settlement_manager.rs")),
            ("common-table",include_str!("table/mod.rs")),
            ("shared-reception",include_str!("composite_reception.rs")),
            ("shared-client",include_str!("composite_client.rs")),
            ("shared-workflow",include_str!("composite_workflow.rs")),
        ] {
            assert!(!source.contains("freight_table_cell_galley("),
                "{name}: old bool-emphasis rendering has returned");
            assert!(!source.contains("client_table_cell_galley("),
                "{name}: old bool-emphasis rendering has returned");
        }
    }

    #[test]
    fn money_quantity_and_row_total_have_shared_contrast(){
        assert_eq!(management_table_cell_color(ManagementTableCellRole::Money),text_ink(TextRole::Value,TextState::Normal));
        assert_eq!(management_table_cell_color(ManagementTableCellRole::Quantity),text_ink(TextRole::Value,TextState::Normal));
        assert_eq!(management_table_cell_color(ManagementTableCellRole::RowTotal),text_ink(TextRole::Value,TextState::Normal));
        assert_eq!(management_table_cell_color(ManagementTableCellRole::Category),text_ink(TextRole::Label,TextState::Normal));
        assert_eq!(management_table_money_font(),data_value_font(DataValueKind::Money,DataValueContext::Table));
        assert_eq!(data_value_font(DataValueKind::Money,DataValueContext::Form),FontId::monospace(16.0));
    }
}

/// Proportional text roles for custom-painted text and caret measurements.
pub fn metadata_font()->FontId{FontId::proportional(FONT_METADATA)}
/// Selected address is a primary value, not a heading or search-list row.
pub fn address_detail_primary_font()->FontId{FontId::proportional(FONT_SECTION_HEADING)}
/// Measured and painted address line boxes share the typography role metrics.
pub(crate) fn address_detail_line_heights()->(f32,f32){
    (spec(Role::Section).line,spec(Role::FieldLabel).line)
}
pub(crate) fn address_detail_primary_galley(ui:&egui::Ui,text:&str,width:f32)->std::sync::Arc<egui::Galley>{
    let format=egui::TextFormat{
        font_id:address_detail_primary_font(),
        color:text_ink(TextRole::Value,TextState::Normal),
        line_height:Some(address_detail_line_heights().0),
        ..Default::default()
    };
    let mut job=egui::text::LayoutJob::single_section(text.to_owned(),format);
    job.wrap.max_width=width;
    ui.fonts_mut(|fonts|fonts.layout_job(job))
}
/// Postal code and building name are related secondary values, not status.
pub fn address_detail_metadata(text:&str)->RichText{
    RichText::new(text).size(FONT_COMPACT_SECONDARY_TEXT)
        .line_height(Some(address_detail_line_heights().1))
        .color(text_ink(TextRole::Label,TextState::Normal))
}
pub fn body_font()->FontId{FontId::proportional(FONT_BODY)}
pub fn reception_source_font()->FontId{FontId::proportional(FONT_RECEPTION_SOURCE_TEXT)}
pub fn ocr_review_font()->FontId{FontId::proportional(FONT_OCR_REVIEW_TEXT)}


#[cfg(test)]
mod shared_text_hierarchy_contract_tests{
    use super::*;
    #[test]
    fn roles_and_states_resolve_to_approved_palette(){
        for (role,normal) in [
            (TextRole::Heading,Color32::from_gray(237)),
            (TextRole::Value,Color32::from_gray(237)),
            (TextRole::Label,Color32::from_gray(185)),
            (TextRole::Metadata,Color32::from_gray(153)),
        ]{
            assert_eq!(text_ink(role,TextState::Normal),normal);
            for (state,expected) in [
                (TextState::Missing,Color32::from_gray(153)),
                (TextState::Pending,Color32::from_gray(153)),
                (TextState::Unconfirmed,Color32::from_gray(153)),
                (TextState::Disabled,Color32::from_gray(124)),
                (TextState::Placeholder,Color32::from_gray(96)),
                (TextState::Info,Color32::from_rgb(160,205,255)),
                (TextState::ActionRequired,Color32::from_rgb(255,228,188)),
                (TextState::Error,Color32::from_rgb(240,160,160)),
                (TextState::Complete,Color32::from_rgb(155,221,176)),
            ]{
                assert_eq!(text_ink(role,state),expected,"{role:?}/{state:?}");
            }
        }
    }

    #[test]
    fn missing_values_and_query_state_are_distinct_from_real_zero(){
        assert_eq!(TextState::value(Some(0_i64).is_some()),TextState::Normal);
        assert_eq!(TextState::value(None::<i64>.is_some()),TextState::Unconfirmed);
        assert_eq!(TextState::optional(false),TextState::Missing);
        assert_eq!(TextState::query(false),TextState::Pending);
        let missing=inline_quantity_amount("Order ",2," / ",None,"unknown",false);
        let known=inline_quantity_amount("Order ",2," / ",Some(0),"unknown",false);
        assert!(missing.sections.iter().any(|s|s.byte_range.start>="Order 2 / ".len()&&s.format.color==text_ink(TextRole::Metadata,TextState::Normal)));
        assert!(known.sections.iter().all(|s|s.format.color==text_ink(TextRole::Value,TextState::Normal)));
        assert_eq!(management_table_cell_color(ManagementTableCellRole::Quantity),text_ink(TextRole::Value,TextState::Normal));
        assert_ne!(crate::theme::ReviewTone::Action.text_color(),crate::theme::ReviewTone::Action.detail_color());
    }

    #[test]
    fn table_and_kpi_state_changes_preserve_font_and_galley_geometry(){
        let ctx=crate::ui_test_support::test_context();
        let _=ctx.run(egui::RawInput::default(),|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                let check=|a:std::sync::Arc<egui::Galley>,b:std::sync::Arc<egui::Galley>|{
                    assert_eq!(a.size(),b.size());
                    assert_eq!(a.text(),b.text());
                    assert_eq!(a.job.sections.len(),b.job.sections.len());
                    for (normal,missing) in a.job.sections.iter().zip(&b.job.sections){
                        assert_eq!(normal.format.font_id,missing.format.font_id);
                        assert_eq!(normal.format.line_height,missing.format.line_height);
                        assert_eq!(normal.format.extra_letter_spacing,missing.format.extra_letter_spacing);
                        assert_eq!(normal.format.color,text_ink(TextRole::Value,TextState::Normal));
                        assert_eq!(missing.format.color,text_ink(TextRole::Metadata,TextState::Normal));
                    }
                };
                check(management_table_cell_galley(ui,"0",ManagementTableCellRole::Money),
                    management_table_cell_galley_with_state(ui,"0",ManagementTableCellRole::Money,TextState::Missing));
                check(freight_summary_large_number_galley(ui,"0"),
                    freight_summary_large_number_galley_with_state(ui,"0",TextState::Pending));
            });
        });
    }
}
