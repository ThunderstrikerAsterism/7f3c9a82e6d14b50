//! Single source of visual tokens for the egui migration.
//! Approved dual-master SSOT and named exceptions:
//! docs/egui-management-ui-ssot.md (2026-11-21).
//! Historical references: src/ui/design-system.json and
//! docs/egui-ui-design-contract.md.
//! Keep screen-specific hard-coded colors and geometry out of view code.

use crate::ui_layout::geometry::SharedAllocationExt as _;
use eframe::egui::{
    self, Color32, CornerRadius, Frame, Stroke, Ui, Vec2,
};

// Base neutral values shared by independent semantic roles. Equal values stay
// centralized without making one component's role depend on another's.
const CHARCOAL_SOFT_SURFACE: Color32 = Color32::from_rgb(0x1A, 0x1A, 0x1C);
const NEUTRAL_33: Color32 = Color32::from_gray(0x33);
const NEUTRAL_60: Color32 = Color32::from_gray(0x60);

// Near-neutral charcoal with a slight cool cast for the darkest workspace surface.
const CANVAS: Color32 = Color32::from_rgb(0x12, 0x12, 0x14);
const HEADER_BG: Color32 = Color32::from_rgb(0x15, 0x15, 0x17);
// Level-2 / primary section surface. Darker than the controls so
// repeated order cards remain distinguishable inside the workflow pane.
// This shared token intentionally updates every egui panel using PANEL.
const PANEL: Color32 = Color32::from_rgb(0x16, 0x16, 0x18);
// Match the modal header, body and footer across the entire base surface.
const MODAL_BG: Color32 = Color32::from_rgb(0x16, 0x16, 0x18);
// Table fills sit slightly above the surrounding surfaces. Keep them independent
// of the modal, disabled-control and general raised-surface roles.
const MANAGEMENT_TABLE_BASE_FILL: Color32 = Color32::from_rgb(25, 25, 27);
const MANAGEMENT_TABLE_ALTERNATE_FILL: Color32 = Color32::from_rgb(30, 30, 32);
const MANAGEMENT_TABLE_HEADER_FILL: Color32 = Color32::from_rgb(35, 35, 37);
// Low-emphasis boundaries share one shade without dictating their geometry.
const SUBTLE_BOUNDARY: Color32 = Color32::from_rgb(59, 57, 65);
const MANAGEMENT_TABLE_ROW_RULE: Color32 = SUBTLE_BOUNDARY;
const MANAGEMENT_TABLE_COLUMN_RULE: Color32 = SUBTLE_BOUNDARY;
pub(crate) const fn management_table_row_fill(index:usize)->Color32{
    if index%2==0{MANAGEMENT_TABLE_BASE_FILL}else{MANAGEMENT_TABLE_ALTERNATE_FILL}
}
const CONTROL_SURFACE: Color32 = Color32::from_rgb(0x2C, 0x2C, 0x2E);
const INPUT_SURFACE: Color32 = Color32::from_rgb(0x2A, 0x2A, 0x2C);
const INPUT_INSET: Color32 = Color32::from_rgb(0x1E, 0x1E, 0x20);
// Strong disabled styling shared by management select and action controls.
// Disabled styling and enabled controls stay separate palette roles.
const DISABLED_ACTION_BG: Color32 = CHARCOAL_SOFT_SURFACE;
const DISABLED_ACTION_TEXT: Color32 = Color32::from_rgb(124, 124, 124);
const DISABLED_ACTION_BORDER: Color32 = SUBTLE_BOUNDARY;
const RAISED: Color32 = Color32::from_rgb(0x22, 0x22, 0x24);
const SELECTED_BUTTON_BG: Color32 = NEUTRAL_33;
// One component-wide floating feedback style; management screens never define
// independent toast backgrounds, dimensions, type sizes or offsets.
const FLOATING_NOTICE_BG: Color32 = RAISED;
const BORDER: Color32 = Color32::from_rgb(0x55, 0x53, 0x5B);
const DIVIDER: Color32 = Color32::from_rgb(0x41, 0x40, 0x47);
// Stronger than the normal 1pt row divider so fixed table headers have a
// readable bottom boundary, including when their final pixel is clipped.
const TABLE_HEADER_OUTLINE: Color32 = Color32::from_rgb(0x6D, 0x6B, 0x73);
const TEXT: Color32 = Color32::from_rgb(237, 237, 237);
const SECONDARY: Color32 = Color32::from_rgb(185, 185, 185);
const MUTED: Color32 = Color32::from_rgb(153, 153, 153);
const PLACEHOLDER_TEXT:Color32=NEUTRAL_60;

/// Information role is independent of typography, widget and business state.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum TextRole {
    Heading,
    Value,
    Label,
    Metadata,
}

/// State is explicit, never inferred from the displayed string or a zero.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum TextState {
    Normal,
    Missing,
    Pending,
    Unconfirmed,
    Disabled,
    Placeholder,
    #[cfg(test)]
    Info,
    ActionRequired,
    Error,
    #[cfg(test)]
    Complete,
}

impl TextState{
    pub const fn value(present:bool)->Self{
        if present{Self::Normal}else{Self::Unconfirmed}
    }
    pub const fn query(ready:bool)->Self{
        if ready{Self::Normal}else{Self::Pending}
    }
    pub const fn optional(present:bool)->Self{
        if present{Self::Normal}else{Self::Missing}
    }
}

pub const fn text_ink(role:TextRole,state:TextState)->Color32{
    match state{
        TextState::Normal=>match role{
            TextRole::Heading|TextRole::Value=>TEXT,
            TextRole::Label=>SECONDARY,
            TextRole::Metadata=>MUTED,
        },
        TextState::Missing|TextState::Pending|TextState::Unconfirmed=>MUTED,
        TextState::Disabled=>DISABLED_ACTION_TEXT,
        TextState::Placeholder=>PLACEHOLDER_TEXT,
        #[cfg(test)]
        TextState::Info=>ReviewTone::Info.text_color(),
        TextState::ActionRequired=>ReviewTone::Action.text_color(),
        TextState::Error=>ReviewTone::Error.text_color(),
        #[cfg(test)]
        TextState::Complete=>ReviewTone::Complete.text_color(),
    }
}
// Review and workflow cards share their fill and border. Control focus
// and linked field highlights use the same hues at higher contrast.
const AMBER_RGB: [u8;3]=[245,158,11];
const BLUE_RGB: [u8;3]=[117,181,255];
const fn accent_with_alpha([r,g,b]:[u8;3],alpha:u8)->Color32{
    Color32::from_rgba_unmultiplied_const(r,g,b,alpha)
}
const AMBER_CARD:Color32=Color32::from_rgb(37,33,25);
const AMBER_EDGE_QUIET:Color32=Color32::from_rgb(123,98,62);
const AMBER_CARD_INK:Color32=Color32::from_rgb(255,215,151);
const AMBER_BODY_INK:Color32=Color32::from_rgb(233,224,208);
const BLUE_CARD:Color32=Color32::from_rgb(25,33,41);
const BLUE_EDGE_QUIET:Color32=Color32::from_rgb(62,98,123);
const BLUE_CARD_INK:Color32=Color32::from_rgb(160,205,255);
const BLUE_BODY_INK:Color32=Color32::from_rgb(208,224,233);
const SELECTION:Color32=accent_with_alpha(BLUE_RGB,255);
const INTERACTION_BLUE_TINT:Color32=accent_with_alpha(BLUE_RGB,20);
const SOURCE_BLOCK_FILL:Color32=Color32::from_rgb(66,66,66);
const SOURCE_CONTEXT_FILL:Color32=Color32::from_rgb(73,73,73);
const MANUAL_ASSIGNMENT_TINT:Color32=INTERACTION_BLUE_TINT;
pub const MANUAL_ASSIGNMENT_STROKE_WIDTH:f32=1.25;
const CARD_BORDER:Color32=DIVIDER;
// Restore the original shared blue pointer feedback; focus stays independent.
const BUTTON_HOVER_BG:Color32=Color32::from_rgb(47,62,74);
const TABLE_ROW_HOVER_BG:Color32=Color32::from_rgb(0x29,0x37,0x48);
const ACTIVE_NAVIGATION_BG:Color32=Color32::from_rgb(0x32,0x49,0x62);
const NAVIGATION_REST_TEXT:Color32=Color32::from_gray(204);
// Strong pointer feedback belongs to controls, not the subdued table/sort tint.
const BUTTON_HOVER_TINT:Color32=accent_with_alpha(BLUE_RGB,66);
const BUTTON_HOVER_LIGHT_BG:Color32=Color32::from_rgb(143,197,255);
const BUTTON_HOVER_LIGHT_BORDER:Color32=Color32::from_rgb(35,103,174);
pub const BUTTON_HOVER_BORDER_WIDTH:f32=2.0;
const LINKED_PREVIEW_BG:Color32=Color32::from_rgb(23,67,109);
const LINKED_PREVIEW_TEXT:Color32=Color32::from_rgb(234,244,255);
const LINKED_PREVIEW_BORDER:Color32=SELECTION;
pub const LINKED_PREVIEW_BORDER_WIDTH:f32=2.0;
const REQUIRED_REVIEW_TEXT:Color32=ORANGE_EMPHASIS_TEXT;
const REQUIRED_REVIEW_BORDER:Color32=SELECTED_ORDER;
const ERROR_BG:Color32=Color32::from_rgb(51,37,37);
const ERROR_TEXT:Color32=Color32::from_rgb(240,160,160);
const ERROR_BORDER:Color32=Color32::from_rgb(199,107,107);
const DANGER_ACTION_BG:Color32=Color32::from_rgb(53,37,37);
const DANGER_ACTION_BORDER:Color32=Color32::from_rgb(117,68,68);
// Persistent single-select state uses the existing shared orange palette;
// transient pointer hover remains blue.
const MANAGEMENT_DROPDOWN_SELECTED_BG: Color32 = ORANGE_EMPHASIS_BG;
const MANAGEMENT_DROPDOWN_HOVER_BG: Color32 = Color32::from_rgb(57, 91, 118);
// Hierarchical category explorer reuses the management dropdown master.
// Exploration is neutral; confirmed filtering uses the existing orange role.
// One fixed popup width independent of the category text/depth.
// 655pt is about 20% wider than the previous 546pt.
pub const CATEGORY_EXPLORER_POPUP_WIDTH:f32=655.0;
// Every category list reserves six common tree rows, without vertical gaps.
// The current parent and its children share that scrollable tree viewport.
pub const CATEGORY_EXPLORER_VISIBLE_ROWS:usize=6;
pub const CATEGORY_EXPLORER_LIST_MAX_HEIGHT:f32=
    CATALOG_TREE_ROW_HEIGHT*CATEGORY_EXPLORER_VISIBLE_ROWS as f32;
pub const CATEGORY_EXPLORER_ANCESTOR_MAX_HEIGHT:f32=144.0;
// Popup footer navigation, breadcrumbs and Apply share the 36pt control baseline.
pub const CATEGORY_EXPLORER_CRUMB_HEIGHT:f32=ACTION_PRIMARY_HEIGHT;
pub const CATEGORY_EXPLORER_SEPARATOR_WIDTH:f32=12.0;
// Fixed standard-action slot, including the arrow and parent-navigation label.
pub const CATEGORY_EXPLORER_BACK_WIDTH:f32=108.0;
const CATEGORY_EXPLORER_ANCESTOR_INK:Color32=MUTED;
const CATEGORY_EXPLORER_SEPARATOR_INK:Color32=Color32::from_gray(110);
pub const CATEGORY_EXPLORER_OMITTED_WIDTH:f32=36.0;
pub const CATEGORY_EXPLORER_APPLY_WIDTH:f32=70.0;
// React workflow.css and receipt-layout.css amber palette; paint only.
const SELECTED_ORDER:Color32=accent_with_alpha(AMBER_RGB,255); // #F59E0B
const ORANGE_EMPHASIS_BG: Color32 = Color32::from_rgb(59, 43, 27); // #3B2B1B
// Dense amber surface for in-control selection and one-touch feedback.
// Persistent cards use the quieter amber card tier.
const ORANGE_EMPHASIS_TEXT:Color32=Color32::from_rgb(255,228,188);
// Checkbox marks are neutral; row/option selection retains its independent orange palette.
const CHECKBOX_CHECKED_BG:Color32=RAISED;
const CHECKBOX_CHECKED_MARK:Color32=BRIGHT;
const CHECKBOX_CHECKED_STROKE_WIDTH:f32=2.0;
const ONE_TOUCH_BG:Color32=ORANGE_EMPHASIS_BG;
const ONE_TOUCH_TEXT:Color32=ORANGE_EMPHASIS_TEXT;
const ONE_TOUCH_BORDER:Color32=SELECTED_ORDER;
pub const ONE_TOUCH_BORDER_WIDTH:f32=2.0;
const ONE_TOUCH_TINT:Color32=accent_with_alpha(AMBER_RGB,18);
// Approved selected shipment row: a single rounded surface, not an
// added left stripe. The enclosing order card retains its own accent.
const WORKFLOW_SELECTED_ROW_TEXT:Color32=Color32::from_rgb(244,214,162);
const WORKFLOW_SELECTED_ROW_BG:Color32=Color32::from_rgb(48,42,34); // #302A22
const WORKFLOW_SELECTED_ROW_BORDER:Color32=Color32::TRANSPARENT;
pub fn workflow_selected_row_fill() -> Color32 {
    WORKFLOW_SELECTED_ROW_BG
}
// Compact working-order cards derive every slot from the actual right pane.
// The horizontal outer inset, inter-control gaps and vertical insets use
// the same 6pt rhythm. Long dealer text cannot move any control.
// Nested order cards use the internal-content tier; no second lower surface.
const WORKFLOW_CARD_BG: Color32 = INPUT_INSET;
const WORKFLOW_CARD_BORDER: Color32 = DIVIDER;
pub const WORKFLOW_CARD_PADDING_X: f32 = SPACE_6;
pub const WORKFLOW_CARD_PADDING_Y: f32 = SPACE_8;
pub const WORKFLOW_CARD_RADIUS: u8 = 7;
pub const WORKFLOW_CARD_GAP: f32 = SPACE_8;
// Compact title and action bands both inset their fixed controls by 6pt.
pub const WORKFLOW_CONTROL_VERTICAL_INSET: f32 = SPACE_6;
pub const WORKFLOW_TITLE_HEIGHT: f32 = 42.0;
pub const WORKFLOW_BOTTOM_HEIGHT: f32 = WORKFLOW_TITLE_HEIGHT;
pub const WORKFLOW_SUMMARY_HEIGHT: f32 = 42.0;
pub const WORKFLOW_SUMMARY_AMOUNT_BASELINE: f32 = 20.0;
pub const WORKFLOW_MENU_WIDTH: f32 = 34.0;
pub const WORKFLOW_BAND_DIVIDER_HEIGHT: f32 = SOFT_DIVIDER_WIDTH;
pub const WORKFLOW_CARD_SLOT_GAP: f32 = SPACE_6;
pub const WORKFLOW_SIGNAL_WIDTH: f32 = 104.0;
pub const WORKFLOW_SIGNAL_BLOCK_HEIGHT: f32 = 30.0;
const WORKFLOW_SIGNAL_BLOCK_BG: Color32 = INPUT_INSET;
const WORKFLOW_SIGNAL_BLOCK_BORDER: Color32 = DIVIDER;
// Square-ish four-stage indicators; group container remains 104×30pt.
pub const WORKFLOW_SIGNAL_SIZE: f32 = 21.0;
pub const WORKFLOW_SIGNAL_HEIGHT: f32 = 20.0;
pub const WORKFLOW_SIGNAL_RADIUS: f32 = 4.0;
pub const WORKFLOW_SIGNAL_BLOCK_RADIUS:f32=5.0;
pub const WORKFLOW_TITLE_LEADING_INSET:f32=SPACE_2;
pub const WORKFLOW_TITLE_TRAILING_INSET:f32=SPACE_4;
pub const WORKFLOW_VAT_TOP_INSET:f32=3.0;
pub const WORKFLOW_SIGNAL_GAP: f32 = 3.0;
const WORKFLOW_SIGNAL_DONE: Color32 = Color32::from_rgb(73, 166, 106);
const WORKFLOW_SIGNAL_DONE_BORDER: Color32 = Color32::from_rgb(105, 198, 136);
const WORKFLOW_SIGNAL_CURRENT: Color32 = Color32::from_rgb(233, 154, 53);
const WORKFLOW_SIGNAL_CURRENT_BORDER: Color32 = Color32::from_rgb(245, 183, 96);
// Initial order review: keep all four outlines visible with no status fill.
const WORKFLOW_SIGNAL_EMPTY: Color32 = Color32::TRANSPARENT;
const WORKFLOW_SIGNAL_EMPTY_BORDER: Color32 = DISABLED_ACTION_TEXT;
const WORKFLOW_SIGNAL_PENDING: Color32 = NEUTRAL_33;
const WORKFLOW_SIGNAL_PENDING_BORDER: Color32 = Color32::from_rgb(85, 85, 85);
const WORKFLOW_VAT_TEXT: Color32 = Color32::from_rgb(185, 215, 246);
// Preserve the existing primary control width at the reference card width.
pub const WORKFLOW_CONTROL_WIDTH: f32 = 154.0;
pub const WORKFLOW_AUX_CONTROL_HEIGHT: f32 = 30.0;
pub const WORKFLOW_ACTION_ROW_HEIGHT: f32 = WORKFLOW_AUX_CONTROL_HEIGHT;
pub const WORKFLOW_TOGGLE_ICON_WIDTH: f32 = 12.0;
// Expanded working-order shipments are a plain list, not a table.
// All rows use one bottom-tier surface; only real hover/selection tint it.
// The header, alternating row fills and product-chip surfaces were removed.
const WORKFLOW_DETAIL_ROW_BG: Color32 = PANEL;
const WORKFLOW_DETAIL_ROW_BORDER: Color32 = DIVIDER;
pub const WORKFLOW_DETAIL_ROW_PADDING_X: f32 = SPACE_12;
// History recipient-detail blocks are independent of workflow product chips.
// Keep their existing 4pt corner radius even when workflow chips are removed.
pub const ORDER_HISTORY_RECIPIENT_BLOCK_RADIUS: f32 = 4.0;
const SUCCESS: Color32 = Color32::from_rgb(169, 218, 181);
const DANGER: Color32 = Color32::from_rgb(255, 180, 180);
const REQUIRED_INPUT_BORDER:Color32=ERROR_BORDER;
const REQUIRED_INPUT_TINT:Color32=Color32::from_rgba_unmultiplied_const(199,107,107,18);
// Product sales status: one palette for dropdown captions, options and table cells.
const SALE_STATUS_SELLING: Color32 = Color32::from_rgb(123, 207, 148);
const SALE_STATUS_SOLD_OUT: Color32 = Color32::from_rgb(231, 122, 120);
const SALE_STATUS_PREPARING: Color32 = Color32::from_rgb(228, 195, 104);
const SALE_STATUS_STOPPED: Color32 = Color32::from_rgb(145, 145, 145);
const BRIGHT: Color32 = Color32::WHITE;
const BRIGHT_TEXT: Color32 = Color32::from_rgb(23, 23, 23);
/// Resting white primary-action palette. Manual unassigned source tokens use 90% of this gray channel.
const LEGACY_SOURCE_REFERENCE_GRAY: u8 = 238;
const PRIMARY_ACTION_FILL: Color32 = BRIGHT;
// Compact inline-cell edit inset; shared with the 4pt and 8pt layout tokens.
pub use crate::ui_tokens::{SPACE_2,SPACE_4,SPACE_6,SPACE_8,SPACE_12,SPACE_16,SPACE_24};
pub const SETTINGS_HELP_ICON_SIZE: f32 = 22.0;
// Settings form field widths in logical egui points.
pub const SETTINGS_OPERATOR_FIELD_WIDTH:f32=112.0;
// Two settings page roles, independent of business tab identity.
pub const SETTINGS_FORM_MAX_WIDTH:f32=760.0;
pub const SETTINGS_REGISTRY_MAX_WIDTH:f32=1140.0;
pub const SETTINGS_PRICE_TIER_NAME_WIDTH:f32=200.0;
pub const SETTINGS_CLIENT_NAME_FIELD_WIDTH:f32=288.0;
pub const SETTINGS_CLIENT_TAG_INPUT_WIDTH:f32=232.0;
pub const SETTINGS_BUSINESS_IDENTITY_FIELD_WIDTH:f32=164.0;
pub const SETTINGS_SENDER_POSTCODE_WIDTH:f32=106.0;
// The common registry table owns account column growth and scroll geometry.
pub const SETTINGS_ACCOUNT_FIELD_WIDTHS:[f32;3]=[148.0,228.0,118.0];
pub const SETTINGS_ACCOUNT_ACTION_COLUMN_WIDTH:f32=180.0;
pub const SETTINGS_ACCOUNT_ACTION_BUTTON_WIDTH:f32=72.0;
pub const SETTINGS_ACCOUNT_PICKER_MAX_WIDTH:f32=278.0;
// Popup-edited dispatch registry: approved bounded FHD layout.
pub const SETTINGS_DISPATCH_COLUMNS:[f32;4]=[160.0,300.0,125.0,220.0];
pub const SETTINGS_DETAIL_ACTION_WIDTH:f32=176.0;
pub const SETTINGS_DISPATCH_ACTION_BUTTON_WIDTH:f32=56.0;
pub const SETTINGS_DISPATCH_ADDRESS_SEARCH_WIDTH:f32=96.0;
pub const SETTINGS_BUSINESS_COLUMNS:[f32;3]=[220.0,190.0,140.0];
pub const SETTINGS_CHANNEL_COLUMNS:[f32;4]=[180.0,140.0,160.0,140.0];
pub const SETTINGS_SENDER_COLUMNS:[f32;4]=[160.0,300.0,240.0,78.0];
pub const SPACING: f32 = SPACE_8;
const HEADER_PADDING_X: i8 = SPACE_16 as i8;
pub const HEADER_DRAG_STRIP: f32 = 8.0;
// Semantic spacing contracts; existing values are deliberately unchanged.
pub const MANAGEMENT_TITLE_TOP_INSET: f32 = SPACE_12;
pub const MANAGEMENT_TITLE_TAB_GAP: f32 = SPACE_8;
pub const MANAGEMENT_HEADER_CONTENT_GAP: f32 = SPACE_24;
pub const MANAGEMENT_AUXILIARY_BODY_GAP: f32 = SPACE_12;
pub const SETTINGS_CARD_STACK_GAP: f32 = SPACE_12;
pub const SETTINGS_FOOTER_GAP: f32 = SPACE_8;
pub const SECTION_PADDING: f32 = SPACE_12;
// One structural section-divider geometry across Reception, management and modal sections.
pub const SECTION_DIVIDER_GAP: f32 = SPACE_12;
pub const SECTION_DIVIDER_HEIGHT: f32 = 2.0 * SECTION_DIVIDER_GAP + SOFT_DIVIDER_WIDTH;
// Reception cards use one 8pt vertical inset on both edges.
pub const RECEPTION_PANE_PADDING_Y: f32 = SPACE_8;
// The source highlight extends 3.5pt beyond glyph ink. Reserve 4pt inside
// the shared document viewport so edge tokens retain their complete border.
pub const SOURCE_DOCUMENT_TEXT_MARGIN: i8 = 4;
// Source's current-client summary is supporting information beside a
// primary editor. Use master row/subsection roles, not a second editor.
const RECEPTION_CLIENT_SUMMARY_BG: Color32 = CHARCOAL_SOFT_SURFACE;
const RECEPTION_CLIENT_SUMMARY_BORDER: Color32 = DIVIDER;
// The 34pt title row still fully accommodates the standard "+ 새 주문"
// button and other header controls without shortening their labels.
pub(crate) const JOINED_SELECTOR_OUTER_HEIGHT: f32 = 34.0;
pub const SECTION_HEADER_HEIGHT: f32 = JOINED_SELECTOR_OUTER_HEIGHT;
/// Structural section accent and heading row, shared with maximum form budgets.
pub const MODAL_SECTION_TITLE_HEIGHT: f32 = 23.0;
// Recipient navigator in a section title row: same segmented inset surface
// and 28pt arrow targets as the Order History date picker, with the current
// recipient name and 1/N progress between arrows. No extra tab/body row.
pub const RECEPTION_RECIPIENT_NAV_ARROW_WIDTH:f32 = MANAGEMENT_DATE_NAV_BUTTON_WIDTH;
const RECEPTION_RECIPIENT_NAV_NAME_WIDTH:f32 = 116.0;
pub const RECEPTION_RECIPIENT_NAV_COUNT_WIDTH:f32 = 38.0;
// Clear non-interactive end stops. Their darker face and near-background
// vector chevrons are deliberately lower contrast than active arrows.
const RECEPTION_RECIPIENT_NAV_DISABLED_BG:Color32 = PANEL;
const RECEPTION_RECIPIENT_NAV_DISABLED_ICON:Color32 =
    Color32::from_rgb(72,72,72);
pub const RECEPTION_RECIPIENT_NAV_WIDTH:f32 =
    2.0*RECEPTION_RECIPIENT_NAV_ARROW_WIDTH
    +RECEPTION_RECIPIENT_NAV_NAME_WIDTH
    +RECEPTION_RECIPIENT_NAV_COUNT_WIDTH
    +2.0*FRAME_STROKE_WIDTH;
// Compact reception header only; ordinary management/modal rules stay 12pt.
pub const RECEPTION_SECTION_DIVIDER_GAP: f32 = SPACE_8;
const RECEPTION_SECTION_DIVIDER_HEIGHT: f32 =
    2.0 * RECEPTION_SECTION_DIVIDER_GAP + SOFT_DIVIDER_WIDTH;
// Canvas/footer clearance must be counted in the message editor's height.
pub const RECEPTION_MESSAGE_ACTION_GAP: f32 = RECEPTION_SECTION_DIVIDER_HEIGHT;
// Delivery detail grid: full-width rows and paired contact cells.
// The address label column stays aligned with the first contact input.
pub const RECIPIENT_LABEL_WIDTH: f32 = 56.0;
pub(crate) fn reception_delivery_tabs_compact_width()->f32{
    RECEPTION_RECIPIENT_NAV_WIDTH+220.0
}
pub const RECIPIENT_LABEL_GAP: f32 = SPACE_8;
pub const RECIPIENT_ROW_GAP: f32 = SPACING;
pub const RECIPIENT_PHONE_COLUMN_GAP: f32 = SPACE_4;
pub const RECIPIENT_MOBILE_INPUT_WIDTH: f32 = 150.0;
pub const RECIPIENT_CONTACT_NUMBER_WIDTH: f32 = 128.0;
pub const RECIPIENT_CONTACT_NAME_MIN_WIDTH: f32 = 110.0;
pub const PANEL_GAP: f32 = SPACE_6;
// Kakao dock toolbar: one compact row (2pt vertical gap around 22pt controls).
// Only its body rect is passed to the Win32 dock.
pub const KAKAO_TOOLBAR_HEIGHT: f32 = 26.0;
const KAKAO_CONTROL_HEIGHT: f32 = 22.0;
pub const KAKAO_TOOLBAR_PAD_X: f32 = SPACE_4;
// Deliberately separate the Kakao identity icon from the mode group;
// mode-to-mode spacing stays at the shared 4pt.
pub const KAKAO_ICON_MODE_GAP: f32 = SPACE_8;
pub const KAKAO_MENU_ICON_SIZE: f32 = 20.0;
const KAKAO_ICON_YELLOW: Color32 = Color32::from_rgb(254,229,0);
const KAKAO_ICON_INK: Color32 = Color32::from_rgb(40,35,36);
// Splitter hit target stays 6pt; only the painted line is 1pt (2pt on hover).
pub const DOCK_SPLITTER_LINE: f32 = 1.0;
pub const DOCK_SPLITTER_HOVER_LINE: f32 = 2.0;
pub const SOFT_DIVIDER_WIDTH: f32 = 1.0;
pub const FRAME_STROKE_WIDTH: f32 = 1.0;
pub const SELECTION_STROKE_WIDTH:f32=1.0;
pub const INPUT_HIGHLIGHT_STROKE_WIDTH:f32=2.0;
pub const REQUIRED_INPUT_STROKE_WIDTH:f32=INPUT_HIGHLIGHT_STROKE_WIDTH;
// Radius hierarchy: modal shell 9pt, section cards 8pt, controls 6pt, source chips 4pt.
pub const CONTROL_RADIUS: u8 = 6;
pub const SECTION_RADIUS: u8 = 8;
pub const PANEL_RADIUS: u8 = 9;
pub const INPUT_HEIGHT: f32 = 36.0;
// Shared order-history date toolbar geometry. Keep all controls centered in
// the 36pt row; the date navigation arrows have identical 28pt hit targets.
pub const MANAGEMENT_DATE_NAV_BUTTON_WIDTH: f32 = 28.0;
pub const MANAGEMENT_DATE_CALENDAR_BUTTON_WIDTH: f32 = INPUT_HEIGHT;
pub const MANAGEMENT_DATE_RANGE_SEPARATOR_WIDTH: f32 = SPACE_16;
pub const MANAGEMENT_DATE_CONTROL_GAP: f32 = SPACE_8;
pub const ACTION_PRIMARY_HEIGHT: f32 = 36.0;
pub const ACTION_STANDARD_HEIGHT: f32 = 34.0;
pub const ACTION_EMPHASIZED_HEIGHT: f32 = ACTION_STANDARD_HEIGHT;
pub const ACTION_QUIET_HEIGHT: f32 = 32.0;
// Equal width for the existing read/unread labels in notification rows.
pub const NOTIFICATION_READ_ACTION_WIDTH:f32=3.0*ACTION_STANDARD_HEIGHT;
// Reserve space for the single-row order total at the bottom of its pane.
// The four freight KPIs remain separate cards, each with a centered value
// above its supporting label (not a merged summary strip).
pub const FREIGHT_SUMMARY_CARD_WIDTH: f32 = 228.0;
// Size all geometry from the two text roles: 28pt value, 13pt label.
// Number line 34 + label line 18 + gap 2 + padding 12*2 + border 2 = 80pt.
pub use crate::ui_tokens::{FREIGHT_SUMMARY_NUMBER_LINE_HEIGHT,FREIGHT_SUMMARY_LABEL_LINE_HEIGHT};
pub const FREIGHT_SUMMARY_TEXT_GAP: f32 = SPACE_2;
pub const FREIGHT_SUMMARY_PADDING_X: f32 = SPACE_12;
pub const FREIGHT_SUMMARY_PADDING_Y: f32 = SPACE_12;
pub const FREIGHT_SUMMARY_CARD_HEIGHT: f32 =
    FREIGHT_SUMMARY_NUMBER_LINE_HEIGHT + FREIGHT_SUMMARY_LABEL_LINE_HEIGHT
    + FREIGHT_SUMMARY_TEXT_GAP
    + 2.0 * (FREIGHT_SUMMARY_PADDING_Y + FRAME_STROKE_WIDTH);
// Reception item/freight rows share the compact table geometry. The summary
// remains a separate fixed-height strip below its own scrolling content.
pub const RECEPTION_ITEMS_ROW_HEIGHT: f32 = MANAGEMENT_COMPACT_ROW_HEIGHT;
// Reception item table: only product text ellipsizes; quantity and amount
// columns never expand or contract with their values or the pane width.
// On very narrow panes the fixed minimum table scrolls horizontally.
const RECEPTION_ITEMS_PRODUCT_MIN_WIDTH: f32 = 180.0;
pub const RECEPTION_ITEMS_QTY_WIDTH: f32 = 84.0; // left stepper + 999개
pub const RECEPTION_ITEM_REMOVE_WIDTH: f32 = 28.0;
pub const RECEPTION_VAT_COLUMN_WIDTH: f32 = 108.0;
pub const RECEPTION_VAT_QUANTITY_WIDTH: f32 = 72.0;
pub const RECEPTION_VAT_MONEY_WIDTH: f32 = 116.0;
pub const RECEPTION_VAT_TABLE_MIN_WIDTH: f32 = 134.0 + RECEPTION_VAT_QUANTITY_WIDTH
    + RECEPTION_VAT_COLUMN_WIDTH + 2.0 * RECEPTION_VAT_MONEY_WIDTH;
pub const RECEPTION_ITEMS_AMOUNT_MAX_WIDTH: f32 = 136.0; // up to 99,999,999원
pub const RECEPTION_ITEMS_MIN_TABLE_WIDTH: f32 =
    RECEPTION_ITEMS_PRODUCT_MIN_WIDTH + RECEPTION_ITEMS_QTY_WIDTH
    + RECEPTION_ITEMS_AMOUNT_MAX_WIDTH;
// A shipment's items/freight and the order-wide VAT/total are separate cards.
// Single source of truth for section height budgeting (including the rule).
pub const RECEPTION_SECTION_CHROME_HEIGHT: f32 =
    2.0 * RECEPTION_PANE_PADDING_Y
    + SECTION_HEADER_HEIGHT + RECEPTION_SECTION_DIVIDER_HEIGHT;
const RECEPTION_RECIPIENT_BODY_HEIGHT: f32 =
    4.0 * INPUT_HEIGHT + 3.0 * RECIPIENT_ROW_GAP;
pub const RECEPTION_RECIPIENT_SECTION_HEIGHT: f32 =
    RECEPTION_SECTION_CHROME_HEIGHT + RECEPTION_RECIPIENT_BODY_HEIGHT;
pub const RECEPTION_ORDER_TOTAL_SECTION_HEIGHT: f32 =
    RECEPTION_SECTION_CHROME_HEIGHT + RECEPTION_TOTAL_HEIGHT;
pub const RECEPTION_ORDER_TOTAL_SECTION_GAP: f32 = SPACE_8;
// VAT modal recipient list is a distinct bounded scroll region with a
// visible surface; always reserve five 42pt rows, grow up to ten before scroll.
pub const RECEPTION_VAT_LIST_MIN_VISIBLE_ROWS: usize = 5;
pub const RECEPTION_VAT_MODAL_WIDTH: f32 = 720.0;
pub const RECEPTION_VAT_LIST_ROW_HEIGHT: f32 = MANAGEMENT_COMPACT_ROW_HEIGHT;

pub const RECEPTION_TOTAL_HEIGHT: f32 = 56.0;
pub const HEADER_HEIGHT: f32 = 62.0;
pub const NAV_HEIGHT: f32 = 44.0;
pub(crate) const NAVIGATION_STRIP_INSET: i8 = 3;
pub(crate) const MAIN_NAVIGATION_STRIP_HEIGHT: f32 =
    NAV_HEIGHT + 2.0 * NAVIGATION_STRIP_INSET as f32;
// Both navigation levels remain comfortable click targets; hierarchy comes
// from placement, active colors and the 18pt/16pt typography difference.
const MANAGEMENT_TAB_HEIGHT: f32 = 38.0;
// The top of every management page's primary outlined content card aligns
// with Freight > Shipping Group Assignment (the approved reference).
// The offset starts at the management page's content origin, not at the
// window origin, so resizing the Kakao pane never changes its alignment.
// The approved Freight > Shipping Group Assignment uses the ACTUAL
// management-page title inset (12pt total including the 6pt workspace
// gutter), then 8pt title-to-tabs, 12pt tabs-to-KPIs and 12pt KPIs-to-card.
// The three top-content frames also each advance the parent by the default
// 8pt item spacing. Do not revive the older 12pt/16pt pre-title-inset layout.
const MANAGEMENT_REFERENCE_HEADING_LINE_HEIGHT: f32 =
    crate::ui_tokens::FONT_PAGE_HEADING + 8.0;
pub fn management_primary_card_top_offset(available_width: f32) -> f32 {
    // KPIs are inset 12pt on each side. Wrapped rows must use this same
    // interior width or the reference card jumps at narrow split widths.
    let card_content_width=(available_width-2.0*SECTION_PADDING).max(0.0);
    let cards_per_row = (((card_content_width + SPACE_8) /
        (FREIGHT_SUMMARY_CARD_WIDTH + SPACE_8)).floor() as usize).clamp(1, 4);
    let rows = 4_usize.div_ceil(cards_per_row);
    let summary_height = rows as f32 * FREIGHT_SUMMARY_CARD_HEIGHT
        + rows.saturating_sub(1) as f32 * SPACE_8;
    MANAGEMENT_REFERENCE_HEADING_LINE_HEIGHT
        + (MANAGEMENT_TITLE_TOP_INSET-PANEL_GAP) + MANAGEMENT_TITLE_TAB_GAP
        + MANAGEMENT_TAB_HEIGHT + 2.0*f32::from(NAVIGATION_STRIP_INSET) + MANAGEMENT_HEADER_CONTENT_GAP
        + summary_height + MANAGEMENT_AUXILIARY_BODY_GAP + SPACING * 3.0
}

// Manual classification uses the live Reception source-pane width rather
// than a separate percentage. The right worksheet receives the remaining
// width and scrolls only when the viewport cannot fit both minimums.
pub const MANUAL_DIALOG_MAX_WIDTH: f32 = 1760.0;
pub const DIRECT_INPUT_DIALOG_MAX_WIDTH: f32 = 1024.0;
pub const MANUAL_DIALOG_SIDE_GAP: f32 = 36.0;
pub const MANUAL_SOURCE_MIN_WIDTH: f32 = 250.0; // Reception source-pane minimum
pub const MANUAL_SHEET_MIN_WIDTH: f32 = RECEPTION_VAT_TABLE_MIN_WIDTH + RECEPTION_ITEM_REMOVE_WIDTH
    + 2.0 * SECTION_PADDING;
pub const MANUAL_COLUMN_GAP: f32 = SPACE_12;
pub const RECEPTION_ITEMS_TO_FREIGHT_GAP: f32 = SPACE_12;
pub const MANUAL_ITEMS_CARD_MIN_HEIGHT: f32 = 340.0 + (RECEPTION_ITEMS_TO_FREIGHT_GAP - SPACE_8);
// Shared native modal/table roles. Manual source and spreadsheet-like rows
// inherit these values instead of locally painted one-off geometry.
// Popup chrome uses the same neutral surface hierarchy as the Freight
// Shipping-Group Assignment master. No independent popup color palette.
const MODAL_SECTION_BG: Color32 = Color32::from_rgb(0x19, 0x19, 0x1B);
// Approved OCR review chrome is now the common popup structural master.
// These are visual-role tokens; pane counts and OCR document gutters remain
// content-specific. Changing one master token updates all adopted dialogs.
pub const MODAL_MASTER_WORKSPACE_TOOLBAR_HEIGHT: f32 = 40.0;
// Clearance from the title divider to the status/action row.
// Rebalance the visible outer-frame-to-control and control-to-rule gaps.
pub const MODAL_MASTER_DESCRIPTIVE_HEADER_HEIGHT: f32 = 84.0;
pub const MODAL_MASTER_WORKSPACE_GAP: f32 = SPACE_12;
pub const MODAL_MASTER_CONTENT_INSET: f32 = SPACE_12;
pub const MODAL_HEADER_HEIGHT: f32 = 56.0;
pub const MODAL_FOOTER_HEIGHT: f32 = 58.0;
pub const MODAL_SECTION_PADDING: f32 = SPACE_12;
// Equal clearance above and below the divider in every modal section.
// Kept separate from frame padding so the layout role is explicit.
#[cfg(test)]
pub const MODAL_SECTION_HEADER_RULE_GAP: f32 = SECTION_DIVIDER_GAP;
pub const MODAL_FORM_GRID_GAP:f32=SPACE_24;
pub(crate) const REQUIRED_STAR_TEXT_SIZE:f32=21.0;
pub(crate) const fn required_star_ink()->Color32{Color32::from_rgb(255,32,32)}
pub const MODAL_PANEL_PADDING_X: f32 = SPACE_12;
pub const MODAL_PANEL_PADDING_Y: f32 = SPACE_12;
pub const MODAL_DECISION_MAX_WIDTH: f32 = 560.0;
pub const MODAL_DEFAULT_MAX_WIDTH: f32 = 880.0;
/// Address confirmation is a compact form, not a result-list workspace.
pub const ADDRESS_DETAIL_MODAL_WIDTH: f32 = 660.0;
// Product detail uses the standard 880pt two-column editor width while
// preserving the fixed 320pt image and the shared Kakao-safe modal master.
pub const PRODUCT_DETAIL_MODAL_WIDTH: f32 = MODAL_DEFAULT_MAX_WIDTH;
pub const PRODUCT_DETAIL_IMAGE_SIZE: f32 = 320.0;
pub const MODAL_VIEWPORT_GUTTER: f32 = 18.0;
// Shared management list roles; the client page does not invent row geometry.
// CategoryTree master: every depth uses the same row, slots and guide geometry.
pub const CATALOG_TREE_ROW_HEIGHT:f32 = MANAGEMENT_COMPACT_ROW_HEIGHT;
pub const CATALOG_TREE_INDENT:f32 = 24.0;
pub const CATEGORY_EXPLORER_CRUMB_TEXT_INSET:f32=SPACE_6;
const CATALOG_TREE_SELECTED_INK:Color32 = ORANGE_EMPHASIS_TEXT;
// Keep category search useful without stretching a single field across
// the full management panel width.
pub const CATALOG_SEARCH_WIDTH:f32 = 560.0;
// The category map has no title/help row: search and the two existing
// operations share the same 36pt toolbar. Below this width only, stack them.
pub const CATALOG_MAP_TOOLBAR_ACTIONS_WIDTH:f32 = 260.0;
pub const CATALOG_MAP_TOOLBAR_STACK_WIDTH:f32 =
    CATALOG_MAP_TOOLBAR_ACTIONS_WIDTH+MANAGEMENT_SEARCH_MIN_WIDTH+SPACE_12;
// Category breadcrumb selectors must reserve a predictable width so that
// trailing ancestors are preserved via typography::fit_category_path.
pub const CATEGORY_PATH_PICKER_WIDTH:f32 = 280.0;
// Product-list filter trigger only; do not enlarge the modal category picker
// or the separate 655pt popup. 280pt × 1.30 = 364pt.
pub const PRODUCT_CATEGORY_FILTER_TRIGGER_WIDTH:f32 =
    CATEGORY_PATH_PICKER_WIDTH*1.30;
pub const CATEGORY_PATH_PICKER_TEXT_PADDING:f32 = 32.0;
// Reserve the right-side change-location action when painting a category
// ancestor path in the editable category detail pane.
pub const CATEGORY_PARENT_ACTION_RESERVE_WIDTH:f32 = 128.0;
// Group list width remains independently configurable; rows and footer use shared components.
pub const FAMILY_LIST_WIDTH:f32 = 460.0;
pub const MANAGEMENT_TABLE_HEADER_HEIGHT: f32 = 36.0;
/// The bottom 2pt stroke is painted inside the fixed 36pt header,
/// so its text centers in the remaining 34pt, never below the baseline.
pub const MANAGEMENT_TABLE_HEADER_OUTLINE_HEIGHT:f32=2.0;
/// Single source of truth for compact, single-line data rows across management,
/// reception, catalog trees and manual entry. Two-line rows are a different role.
pub const MANAGEMENT_COMPACT_ROW_HEIGHT: f32 = 42.0;
// Product table: a full-width, single-line record per product. The six
// columns are identical in browse and edit mode; contextual Save/Cancel
// controls float over the list instead of widening its three price columns.
pub const PRODUCT_TABLE_ROW_HEIGHT:f32 = MANAGEMENT_COMPACT_ROW_HEIGHT;
pub const PRODUCT_TABLE_MIN_WIDTH:f32 = 1100.0;
pub const PRODUCT_TABLE_NAME_MIN_WIDTH:f32 = 340.0;
pub const PRODUCT_TABLE_OPTION_WIDTH:f32 = 182.0;
// 16pt Consolas digits, Korean won suffix, and the existing editor insets.
pub(crate) const WORKSHEET_MONEY_EDITOR_WIDTH:f32 = 132.0;
pub const PRODUCT_TABLE_PRICE_WIDTH:f32 = WORKSHEET_MONEY_EDITOR_WIDTH+SPACE_4;
pub const PRODUCT_TABLE_ACTION_WIDTH:f32 = 100.0;
pub const PRODUCT_TABLE_DISPATCH_WIDTH:f32 = 140.0;
pub const PRODUCT_TABLE_CHANNEL_WIDTH:f32 = 180.0;
// Read-only product picker: one link control instead of two actions.
pub const PRODUCT_PICKER_DIALOG_WIDTH:f32 = 1280.0;
pub const PRODUCT_PICKER_LINK_WIDTH:f32 = 64.0;
pub const PRODUCT_PICKER_MIN_TEXT_WIDTH:f32 = 200.0;
// Client directory explicitly uses one compact, non-wrapping record per row.
pub const MANAGEMENT_CLIENT_ROW_HEIGHT: f32 = MANAGEMENT_COMPACT_ROW_HEIGHT;
// Text-heavy chooser lists show a primary title and a small status line.
// React automatic-message/product-notice rows use a 48pt compact role.
/// Single-line navigation choice, independent of button geometry.
pub const MANAGEMENT_CHOOSER_SINGLE_ROW_HEIGHT: f32 = 32.0;
// Reception client lookup is a full search-and-compare dialog, not a 460pt
// compact confirmation. Own its geometry here instead of per-screen literals.
// The chooser reuses the full 900pt Client Management grid. Reserve enough
// width for four columns, a native scrollbar and the modal's internal padding;
// otherwise the old 760pt dialog forced horizontal scrolling at desktop sizes.
pub const CLIENT_CHOOSER_DIALOG_WIDTH: f32 = 1200.0;
pub const CLIENT_CHOOSER_DIALOG_HEIGHT: f32 = 700.0;
pub const CLIENT_CHOOSER_RESULTS_MAX_HEIGHT: f32 = 460.0;
// Dual-master table geometry contract, approved on 2026-11-21.
// Source of truth: table widths, minimums and spare-width distribution live
// here; neither master screen may redefine them in its view implementation.
// The identical HEADER (36pt) and compact parent ROW (42pt) are shared roles,
// while expandable details and toolbar wrapping are EXPLICIT exceptions.
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ManagementMasterRowPolicy { Fixed, ExpandableDetails }
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ManagementMasterToolbarPolicy { SingleLine, ResponsiveDateWrap }

#[derive(Clone, Copy, Debug)]
pub struct ManagementMasterTableSpec<const N: usize> {
    pub base_columns: [f32; N],
    pub growth_shares: [f32; N],
    pub min_width: f32,
    #[cfg(test)]
    pub row_policy: ManagementMasterRowPolicy,
    #[cfg(test)]
    pub toolbar_policy: ManagementMasterToolbarPolicy,
}

impl<const N: usize> ManagementMasterTableSpec<N> {
    /// Returns per-column widths for a measured DATA viewport, which already
    /// excludes the table scrollbar. Never use it for toolbar-right alignment.
    pub fn widths_for(&self, table_width: f32) -> [f32; N] {
        let extra = (table_width - self.min_width).max(0.0);
        let mut widths = self.base_columns;
        for (width, share) in widths.iter_mut().zip(self.growth_shares) {
            *width += extra * share;
        }
        widths
    }
}

/// Generic management list width allocator. A fixed-header list and its
/// virtual rows must receive the SAME result; data_width excludes scrollbar
/// reservation while the toolbar independently reaches the card's right edge.
pub fn management_weighted_columns<const N:usize>(
    base:[f32;N],shares:[f32;N],data_width:f32,column_gap:f32
)->[f32;N]{
    debug_assert!(column_gap>=0.0 && data_width.is_finite(),
        "invalid management column width parameters");
    debug_assert!(shares.iter().all(|v|*v>=0.0 && v.is_finite()),
        "management spare-space shares cannot be negative");
    debug_assert!((shares.iter().sum::<f32>()-1.0).abs()<0.01,
        "management spare-space shares must sum to 1");
    let min_width=base.iter().sum::<f32>()
        +N.saturating_sub(1) as f32*column_gap;
    let extra=(data_width-min_width).max(0.0);
    let mut widths=base;
    for (width,share) in widths.iter_mut().zip(shares){
        *width+=extra*share;
    }
    widths
}

/// Most content lists assign all remaining width to one text-heavy column.
/// Preserve their individual base widths instead of copying the masters.
pub fn management_single_stretch_columns<const N:usize>(
    base:[f32;N], data_width:f32, column_gap:f32, stretch:usize
)->[f32;N]{
    debug_assert!(stretch<N,"invalid management single-stretch column");
    let mut shares=[0.0;N];
    if let Some(share)=shares.get_mut(stretch){*share=1.0;}
    management_weighted_columns(base,shares,data_width,column_gap)
}

/// Minimum width is derived from the column definitions and the shared gap.
const fn management_columns_min_width<const N:usize>(base:[f32;N],gap:f32)->f32{
    let mut sum=0.0;
    let mut i=0;
    while i<N{sum+=base[i];i+=1;}
    sum+N.saturating_sub(1) as f32*gap
}
const FREIGHT_ASSIGNMENT_BASE_COLUMNS:[f32;6]=[44.0,202.0,104.0,258.0,150.0,164.0];
const ORDER_HISTORY_BASE_COLUMNS:[f32;7]=[112.0,156.0,204.0,126.0,124.0,224.0,276.0];

// Freight > Shipping Group Assignment: selection, product, color/option,
// category, shipping group, settings. Fixed 42pt rows; 6 columns + 5 gaps.
// Preserve the product slot and reserve both insets for the 16pt settings action.
pub const FREIGHT_ASSIGNMENT_MASTER_TABLE: ManagementMasterTableSpec<6> =
    ManagementMasterTableSpec {
        base_columns: FREIGHT_ASSIGNMENT_BASE_COLUMNS,
        growth_shares: [0.0, 0.64, 0.0, 0.36, 0.0, 0.0],
        min_width: management_columns_min_width(FREIGHT_ASSIGNMENT_BASE_COLUMNS,FREIGHT_ASSIGNMENT_COL_GAP),
        #[cfg(test)]
        row_policy: ManagementMasterRowPolicy::Fixed,
        #[cfg(test)]
        toolbar_policy: ManagementMasterToolbarPolicy::SingleLine,
    };

// Order History: date, client, shipment/product, management status,
// billed total, payment confirmation, actions. Expandable DETAIL rows
// retain their variable heights; only the parent row uses compact 42pt.
pub const ORDER_HISTORY_MASTER_TABLE: ManagementMasterTableSpec<7> =
    ManagementMasterTableSpec {
        base_columns: ORDER_HISTORY_BASE_COLUMNS,
        growth_shares: [0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0],
        min_width: management_columns_min_width(ORDER_HISTORY_BASE_COLUMNS,SPACE_8),
        #[cfg(test)]
        row_policy: ManagementMasterRowPolicy::ExpandableDetails,
        #[cfg(test)]
        toolbar_policy: ManagementMasterToolbarPolicy::ResponsiveDateWrap,
    };

// Compatibility aliases: existing consumers continue to receive the
// SAME approved dimensions, never a second independently edited set.
pub const FREIGHT_ASSIGNMENT_COL_GAP: f32 = SPACE_8;
pub const FREIGHT_BULK_GROUP_WIDTH: f32 = 200.0;
pub const FREIGHT_ASSIGNMENT_ROW_HEIGHT: f32 = MANAGEMENT_COMPACT_ROW_HEIGHT;
pub const FREIGHT_ASSIGNMENT_TABLE_MIN_WIDTH: f32 =
    FREIGHT_ASSIGNMENT_MASTER_TABLE.min_width;
pub const ORDER_HISTORY_TABLE_MIN_WIDTH: f32 =
    ORDER_HISTORY_MASTER_TABLE.min_width;
// Direct row-entry group management: redistribute the former action column
// and its separator to member names, preserving the existing table minimum.
pub const FREIGHT_RATE_COL_WIDTHS: [f32;3] = [450.0,112.0,687.0];
pub const FREIGHT_RATE_TABLE_MIN_WIDTH:f32 =
    management_columns_min_width(FREIGHT_RATE_COL_WIDTHS,FREIGHT_ASSIGNMENT_COL_GAP);
// Combination details are now opened directly from the row. Redistribute
// the former action column and separator to the combination description.
pub const FREIGHT_COMBINATION_HISTORY_COL_WIDTHS:[f32;4] = [745.0,160.0,160.0,140.0];
pub const FREIGHT_GROUP_HISTORY_COL_WIDTHS:[f32;6] =
    [190.0,142.0,400.0,150.0,260.0,115.0];

// Daily settlement is two accounting tables, not the six-column freight
// editor: reserve numeric columns before handing the spare width to names
// and receipt memo. Long account details remain available on cell hover.
pub const SETTLEMENT_ORDER_COL_WIDTHS:[f32;9] =
    [160.0,130.0,92.0,130.0,140.0,110.0,138.0,198.0,139.0];
pub const SETTLEMENT_PAYMENT_COL_WIDTHS:[f32;7] =
    [172.0,180.0,254.0,141.0,126.0,126.0,260.0];
pub const SETTLEMENT_KPI_CARD_WIDTH:f32 = 278.0;
// Client name, phone and terms stay compact; the address takes remaining
// width. Do not force freight/product's 1320pt grid on the client list.
pub const MANAGEMENT_CLIENT_TABLE_MIN_WIDTH: f32 = 900.0;
pub const MANAGEMENT_CLIENT_TAG_COLUMN_WIDTH:f32=280.0;
pub const MANAGEMENT_CLIENT_TAG_TABLE_MIN_WIDTH:f32=
    MANAGEMENT_CLIENT_TABLE_MIN_WIDTH+MANAGEMENT_CLIENT_TAG_COLUMN_WIDTH;
// React shipping.css constrains lengthy freight lists to a 60vh scroll
// region; native management tables keep both axes inside that region.
pub const MANAGEMENT_TABLE_VIEWPORT_FRACTION: f32 = 0.60;
pub const MANAGEMENT_SEARCH_MIN_WIDTH: f32 = 240.0;
/// Approved standard width for single-label management filter selectors.
/// Keep large category-path and bulk-action selectors in their separate roles.
pub const MANAGEMENT_FILTER_DROPDOWN_WIDTH: f32 = 148.0;
// Common single-select menus scroll locally instead of growing beyond the viewport.
// A 148pt toolbar trigger remains compact, while its searchable popup
// provides enough width for a full search field and single-line options.
/// Selectable option hit box: 14pt Korean label needs symmetric vertical ink
/// clearance rather than egui's small natural-height selectable row.
// Width reserved for the two original client-list actions on one toolbar row.
// Match the actual two button widths plus their shared spacing, rather
// than leaving a large unused gap after the search field.
pub const MANAGEMENT_TOOLBAR_ACTIONS_WIDTH: f32 = 272.0;
// Avoid an excessively stretched client search field in wide windows.
pub const MANAGEMENT_CLIENT_SEARCH_MAX_WIDTH: f32 = 680.0;
// Reserve enough width for a single search field and two unchanged
// right-aligned actions; in a narrow split-pane they stack on two lines.
pub const MANAGEMENT_CLIENT_TOOLBAR_STACK_WIDTH: f32 = 700.0;
/// Two Excel queue actions occupy one trailing slot of the shared 36pt
/// management toolbar. Stack below search only in genuinely narrow panes.
pub const MANAGEMENT_EXCEL_TOOLBAR_ACTIONS_WIDTH: f32 = 330.0;
/// Consistent leading inset for text columns in master headers and rows.
pub const MANAGEMENT_TABLE_TEXT_LEADING_INSET: f32 = SPACE_6;
// Existing React TierBadge palette; color is display-only, never a pricing rule.
const CLIENT_TIER_WHOLESALE_BG: Color32 = Color32::from_rgb(35,76,55);
const CLIENT_TIER_WHOLESALE_TEXT: Color32 = Color32::from_rgb(166,237,192);
const CLIENT_TIER_SEMI_BG: Color32 = Color32::from_rgb(83,69,28);
const CLIENT_TIER_SEMI_TEXT: Color32 = Color32::from_rgb(255,227,147);
const CLIENT_TIER_RETAIL_BG: Color32 = Color32::from_rgb(84,44,48);
const CLIENT_TIER_RETAIL_TEXT: Color32 = Color32::from_rgb(255,178,185);
const CLIENT_TIER_SPECIAL_BG: Color32 = Color32::from_rgb(68,48,92);
const CLIENT_TIER_PRICE4_BG: Color32 = Color32::from_rgb(51,72,95);
const CLIENT_TIER_PRICE4_TEXT: Color32 = Color32::from_rgb(196,219,247);
const CLIENT_TIER_PRICE5_BG: Color32 = Color32::from_rgb(36,83,79);
const CLIENT_TIER_PRICE5_TEXT: Color32 = Color32::from_rgb(166,238,227);
const CLIENT_TIER_SPECIAL_TEXT: Color32 = Color32::from_rgb(218,181,255);
pub const MANAGEMENT_MODAL_BODY_MAX_HEIGHT: f32 = 670.0;
// Fixed cells fit a ten-character client name, an 11-digit phone number
// (plus separators), and a tier badge followed by its transaction terms.
// Recognized source tokens in Reception and classified manual blocks share
// the same subdued gray 1pt outline. Focused blue evidence keeps its own 2pt stroke.
const SOURCE_RECOGNIZED_BORDER: Color32 = NEUTRAL_60;
pub const SOURCE_RECOGNIZED_BORDER_WIDTH: f32 = 1.0;
// All source blocks (Reception, manual classification, and linked focus)
// use one geometry regardless of state. Horizontal padding follows text;
// vertical geometry follows the fixed source-document row.
pub const SOURCE_BLOCK_RADIUS: f32 = 4.0;
pub const SOURCE_BLOCK_HORIZONTAL_PADDING: f32 = 1.5;
/// Normal chip leaves 1pt above and below its 22pt row; the focus stroke
/// can extend into this clearance without shifting any text or adjacent row.
pub const SOURCE_BLOCK_ROW_INSET: f32 = 1.0;
pub const SOURCE_BLOCK_ADJACENT_GAP: f32 = 0.5;
// Unassigned source tokens are 10% dimmer than the primary white button.
// Scale the neutral sRGB channel with rounding; never change the button itself.
const MANUAL_SOURCE_UNASSIGNED_GRAY: u8 = ((LEGACY_SOURCE_REFERENCE_GRAY as u16 * 9 + 5) / 10) as u8;
const MANUAL_SOURCE_UNASSIGNED_FILL: Color32 = Color32::from_rgb(MANUAL_SOURCE_UNASSIGNED_GRAY, MANUAL_SOURCE_UNASSIGNED_GRAY, MANUAL_SOURCE_UNASSIGNED_GRAY);
const MANUAL_SOURCE_UNASSIGNED_TEXT: Color32 = BRIGHT_TEXT;
const MANUAL_SOURCE_UNASSIGNED_BORDER: Color32 = MANUAL_SOURCE_UNASSIGNED_FILL;
const MANUAL_SOURCE_CLASSIFIED_FILL: Color32 = Color32::from_rgb(48, 48, 48);
const MANUAL_SOURCE_CLASSIFIED_TEXT: Color32 = Color32::from_rgb(232, 232, 232);
const MANUAL_SOURCE_CLASSIFIED_BORDER: Color32 = SOURCE_RECOGNIZED_BORDER;
pub const MANUAL_SOURCE_BLOCK_BORDER_WIDTH: f32 = SOURCE_RECOGNIZED_BORDER_WIDTH;


#[derive(Clone, Copy)]
pub enum ButtonRole {
    Primary,
    Progression,
    Standard,
    /// Subdued repeated row action: standard 34pt target, muted ink/surface.
    TableSecondary,
    Emphasized,
    Quiet,
    /// Historical transparent action palette, retained only for its regression fixture.
    #[cfg(test)]
    Ghost,
    Danger,
    Navigation,
    ActiveNavigation,
    ManagementTab,
    ActiveManagementTab,
    ActivePageTab,
    KakaoControl,
    ActiveKakaoControl,
}


/// Visual state is supplied by the component, never inferred from its caption.
/// Geometry and hit testing stay with the component. Hover/focus overlays
/// remain independently composable through the shared highlight module.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) enum VisualState{Normal,Disabled,Hovered,Focused,Selected}
impl VisualState{
    pub(crate) const fn enabled(enabled:bool)->Self{
        if enabled{Self::Normal}else{Self::Disabled}
    }
    pub(crate) const fn pointer(enabled:bool,hovered:bool)->Self{
        if !enabled{Self::Disabled}else if hovered{Self::Hovered}else{Self::Normal}
    }
}

/// Checkbox selection uses a neutral mark, not the orange row selection palette.
#[derive(Clone,Copy,Debug,PartialEq)]
pub(crate) struct CheckboxPalette {
    pub fill:Color32,pub outline:Stroke,pub mark:Stroke,
}
pub(crate) fn checkbox_palette(checked:bool,state:VisualState)->Option<CheckboxPalette>{
    // Unchecked and disabled widgets retain native egui appearance and accessibility.
    if !checked || state==VisualState::Disabled{return None;}
    let outline=match state{
        VisualState::Hovered=>Stroke::new(BUTTON_HOVER_BORDER_WIDTH,SELECTION),
        _=>Stroke::new(FRAME_STROKE_WIDTH,BORDER),
    };
    Some(CheckboxPalette{
        fill:CHECKBOX_CHECKED_BG,outline,
        mark:Stroke::new(CHECKBOX_CHECKED_STROKE_WIDTH,CHECKBOX_CHECKED_MARK),
    })
}

/// Scroll rail geometry is a semantic role, not a screen-local style.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) enum ScrollRailRole{Standard,Table}
#[derive(Clone,Copy,Debug,PartialEq)]
pub(crate) struct ScrollRailGeometry{
    pub width:f32,pub minimum_handle:f32,pub inner_margin:f32,pub outer_margin:f32,
}
pub(crate) const fn scroll_rail_geometry(role:ScrollRailRole)->ScrollRailGeometry{
    let margin=match role{ScrollRailRole::Standard=>SPACE_4,ScrollRailRole::Table=>0.0};
    ScrollRailGeometry{width:10.0,minimum_handle:44.0,inner_margin:margin,outer_margin:margin}
}

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) enum SurfaceRole{
    Workspace,Header,Panel,Section,Summary,Input,Inset,Modal,ModalSection,
    Button,WorkflowCard,FieldAction,NavigationSegment,TableHeader,RaisedInset,Notice,
    WorkflowSignalBlock,WorkflowDetailRow,ReceptionClientSummary,
}

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) struct SurfacePalette{pub fill:Color32,pub border:Color32}

pub(crate) const fn surface_palette(role:SurfaceRole,state:VisualState)->SurfacePalette{
    use SurfaceRole::{
        Workspace, Header, Panel, Section, Summary, Modal, Input, FieldAction, Inset,
        ModalSection, Button, TableHeader, RaisedInset, Notice, WorkflowCard,
        NavigationSegment, WorkflowSignalBlock, WorkflowDetailRow, ReceptionClientSummary,
    };
    let (fill,border)=match role{
        Workspace=>(CANVAS,Color32::TRANSPARENT),
        Header=>(HEADER_BG,Color32::TRANSPARENT),
        Panel=>(PANEL,Color32::TRANSPARENT),
        Section=>(PANEL,CARD_BORDER),
        Summary=>(PANEL,BORDER),
        Modal=>(MODAL_BG,BORDER),
        Input=>(INPUT_SURFACE,BORDER),
        FieldAction|Button=>(CONTROL_SURFACE,BORDER),
        Inset=>(INPUT_INSET,DIVIDER),
        ModalSection=>(MODAL_SECTION_BG,DIVIDER),
        TableHeader=>(MANAGEMENT_TABLE_HEADER_FILL,BORDER),
        RaisedInset=>(RAISED,DIVIDER),
        Notice=>(FLOATING_NOTICE_BG,BORDER),
        WorkflowCard=>(WORKFLOW_CARD_BG,WORKFLOW_CARD_BORDER),
        WorkflowSignalBlock=>(WORKFLOW_SIGNAL_BLOCK_BG,WORKFLOW_SIGNAL_BLOCK_BORDER),
        WorkflowDetailRow=>(WORKFLOW_DETAIL_ROW_BG,WORKFLOW_DETAIL_ROW_BORDER),
        ReceptionClientSummary=>(RECEPTION_CLIENT_SUMMARY_BG,RECEPTION_CLIENT_SUMMARY_BORDER),
        NavigationSegment=>(INPUT_SURFACE,Color32::TRANSPARENT),
    };
    let (fill,border)=match (role,state){
        (Button,VisualState::Selected)=>(SELECTED_BUTTON_BG,BORDER),
        (FieldAction|Button,VisualState::Disabled)=>(DISABLED_ACTION_BG,DISABLED_ACTION_BORDER),
        (NavigationSegment,VisualState::Disabled)=>(RECEPTION_RECIPIENT_NAV_DISABLED_BG,Color32::TRANSPARENT),
        (WorkflowCard,VisualState::Selected)=>(AMBER_CARD,AMBER_EDGE_QUIET),
        (WorkflowDetailRow,VisualState::Selected)=>(WORKFLOW_SELECTED_ROW_BG,WORKFLOW_SELECTED_ROW_BORDER),
        _=>(fill,border),
    };
    SurfacePalette{fill,border}
}

pub(crate) const fn interview_question_fill(current:bool)->Color32{
    if current{RAISED}else{MODAL_SECTION_BG}
}

#[cfg(test)]
#[test]
fn interview_question_surfaces_are_neutral_and_gently_layered(){
    assert_eq!(interview_question_fill(false),Color32::from_rgb(25,25,27));
    assert_eq!(interview_question_fill(true),Color32::from_rgb(34,34,36));
}

pub(crate) const fn workflow_card_palette(selected:bool,preview:bool)->SurfacePalette{
    if selected{surface_palette(SurfaceRole::WorkflowCard,VisualState::Selected)}
    else if preview{SurfacePalette{fill:BLUE_CARD,border:BLUE_EDGE_QUIET}}
    else{surface_palette(SurfaceRole::WorkflowCard,VisualState::Normal)}
}

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) enum BorderRole{Standard,Divider,Focus,TableHeader,TreeGuide}
pub(crate) const fn border_ink(role:BorderRole)->Color32{
    match role{BorderRole::Standard=>BORDER,BorderRole::Divider=>DIVIDER,BorderRole::Focus=>SELECTION,BorderRole::TableHeader=>TABLE_HEADER_OUTLINE,BorderRole::TreeGuide=>Color32::from_rgb(74,74,74)}
}

/// Opaque white is the identity tint, not a UI foreground color.
pub(crate) const fn image_tint()->Color32{Color32::WHITE}

pub(crate) fn shadow_ink(alpha:u8)->Color32{Color32::from_black_alpha(alpha)}

/// Decorative shortcut keys retain neutral backlit edges, never button states.
pub(crate) const fn shortcut_keycap_bevel_inks()->(Color32,Color32){
    (Color32::from_gray(100),Color32::from_gray(20))
}

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) enum IconRole{Secondary,Interactive,Navigation,SortIndicator}
pub(crate) const fn icon_ink(role:IconRole,state:VisualState)->Color32{
    match (role,state){
        (IconRole::Navigation,VisualState::Disabled)=>RECEPTION_RECIPIENT_NAV_DISABLED_ICON,
        (_,VisualState::Disabled)=>text_ink(TextRole::Label,TextState::Disabled),
        (IconRole::SortIndicator,VisualState::Selected)=>SELECTION,
        (IconRole::SortIndicator,_)=>text_ink(TextRole::Metadata,TextState::Normal),
        (IconRole::Interactive|IconRole::Navigation,VisualState::Hovered)=>text_ink(TextRole::Value,TextState::Normal),
        _=>text_ink(TextRole::Label,TextState::Normal),
    }
}

pub(crate) fn role_surface_frame(role:SurfaceRole,state:VisualState,radius:u8)->Frame{
    let palette=surface_palette(role,state);
    let frame=bordered_surface(palette.fill,palette.border,radius);
    // Only independent modal surfaces receive elevation. Cards and nested
    // inset frames keep their existing flat geometry and palette.
    if role==SurfaceRole::Modal{
        frame.shadow(egui::epaint::Shadow{
            offset:[0,SPACE_4 as i8],
            blur:28,
            spread:0,
            color:shadow_ink(156),
        })
    }else{frame}
}

fn navigation_button_visual(
    height:f32,active:bool,state:VisualState
)->(f32,Color32,Color32,Stroke){
    let fill=if active{ACTIVE_NAVIGATION_BG}else{RAISED};
    let ink=match (active,state){
        (_,VisualState::Disabled)=>text_ink(TextRole::Value,TextState::Disabled),
        (true,_)=>text_ink(TextRole::Value,TextState::Normal),
        (false,_)=>NAVIGATION_REST_TEXT,
    };
    (height,fill,ink,Stroke::NONE)
}

pub(crate) fn button_visual(
    role:ButtonRole,state:VisualState,review_white:bool
)->(f32,Color32,Color32,Stroke){
    let enabled=state!=VisualState::Disabled;
    let standard=surface_palette(SurfaceRole::Button,VisualState::Normal);
    let disabled=surface_palette(SurfaceRole::Button,VisualState::Disabled);
    let disabled_ink=text_ink(TextRole::Value,TextState::Disabled);
    let (height, fill, color, stroke): (f32, Color32, Color32, Stroke) = match role {
        ButtonRole::Primary => (ACTION_PRIMARY_HEIGHT, PRIMARY_ACTION_FILL, BRIGHT_TEXT, Stroke::NONE),
        ButtonRole::Progression => (ACTION_STANDARD_HEIGHT, ACTIVE_NAVIGATION_BG, TEXT, Stroke::NONE),
        ButtonRole::Standard => (ACTION_STANDARD_HEIGHT, standard.fill, TEXT, surface_stroke(standard.border)),
        ButtonRole::TableSecondary => (
            ACTION_STANDARD_HEIGHT,
            PANEL,
            SECONDARY,
            Stroke::new(FRAME_STROKE_WIDTH, DIVIDER),
        ),
        ButtonRole::Emphasized => (ACTION_EMPHASIZED_HEIGHT, BRIGHT, BRIGHT_TEXT, Stroke::NONE),
        ButtonRole::Quiet => (ACTION_QUIET_HEIGHT, PANEL, SECONDARY, Stroke::new(FRAME_STROKE_WIDTH,DIVIDER)),
        #[cfg(test)]
        ButtonRole::Ghost => (ACTION_PRIMARY_HEIGHT, Color32::TRANSPARENT, if enabled {SECONDARY} else {DISABLED_ACTION_TEXT}, Stroke::NONE),
        ButtonRole::Danger => (ACTION_STANDARD_HEIGHT, DANGER_ACTION_BG, ERROR_TEXT, Stroke::new(FRAME_STROKE_WIDTH,DANGER_ACTION_BORDER)),
        ButtonRole::Navigation => navigation_button_visual(NAV_HEIGHT,false,state),
        ButtonRole::ActiveNavigation => navigation_button_visual(NAV_HEIGHT,true,state),
        ButtonRole::ManagementTab => navigation_button_visual(MANAGEMENT_TAB_HEIGHT,false,state),
        ButtonRole::ActiveManagementTab | ButtonRole::ActivePageTab =>
            navigation_button_visual(MANAGEMENT_TAB_HEIGHT,true,state),
        ButtonRole::KakaoControl => (KAKAO_CONTROL_HEIGHT, Color32::TRANSPARENT, SECONDARY, Stroke::NONE),
        ButtonRole::ActiveKakaoControl => (KAKAO_CONTROL_HEIGHT, RAISED, TEXT, Stroke::new(FRAME_STROKE_WIDTH,BORDER)),
    };
    // Standard management actions have an explicit disabled appearance.
    // egui's generic disabled tint alone was too close to the enabled state.
    // Callers resolve the parent scope before selecting the visual state.
    let (fill,color,stroke)=if review_white {
        if enabled {
            (BRIGHT, BRIGHT_TEXT, stroke)
        } else {
            (disabled.fill, disabled_ink, stroke)
        }
    }else if !enabled
        && matches!(role,
            ButtonRole::Primary | ButtonRole::Progression | ButtonRole::Standard | ButtonRole::TableSecondary | ButtonRole::Emphasized | ButtonRole::Quiet | ButtonRole::Danger
        )
    {
        (disabled.fill,disabled_ink,surface_stroke(disabled.border))
    }else{(fill,color,stroke)};
    (height,fill,color,stroke)
}

pub(crate) fn field_visual(state:VisualState,enabled_ink:Color32)->(Color32,Color32,Stroke){
    let p=surface_palette(SurfaceRole::FieldAction,state);
    if state==VisualState::Disabled{
        (p.fill,text_ink(TextRole::Value,TextState::Disabled),surface_stroke(p.border))
    }else{
        (p.fill,enabled_ink,Stroke::new(SOFT_DIVIDER_WIDTH,p.border))
    }
}

#[cfg(test)]
mod shared_visual_role_contract_tests{
    use super::*;

    #[test]
    fn anchored_popup_uses_modal_backdrop_and_keeps_menu_geometry(){
        let ctx=egui::Context::default();
        install(&ctx);
        let style=ctx.style();
        let native=Frame::popup(&style);
        let menu=crate::overlay::menu_popup_frame(&ctx);
        let modal=crate::popup::modal_frame();
        assert_eq!((menu.fill,menu.stroke),(modal.fill,modal.stroke));
        assert_eq!((menu.inner_margin,menu.corner_radius),(native.inner_margin,native.corner_radius));
    }

    #[test]
    fn modal_controls_match_and_stand_out_from_the_backdrop(){
        let fill=|role|surface_palette(role,VisualState::Normal).fill;
        let dropdown=field_visual(VisualState::Normal,TEXT);
        let button=button_visual(ButtonRole::Standard,VisualState::Normal,false);
        assert_eq!((dropdown.0,dropdown.2),(button.1,button.3));
        assert_eq!(fill(SurfaceRole::Input),fill(SurfaceRole::NavigationSegment));
        assert!(fill(SurfaceRole::Input).g()<button.1.g());
        for backdrop in [SurfaceRole::Modal,SurfaceRole::ModalSection,SurfaceRole::Panel]{
            assert!(i16::from(button.1.g())-i16::from(fill(backdrop).g())>=16);
            assert!(i16::from(fill(SurfaceRole::Input).g())-i16::from(fill(backdrop).g())>=14);
        }
    }

    #[test]
    fn subtle_boundaries_match_without_losing_header_or_focus_contrast() {
        let subtle = Color32::from_rgb(59, 57, 65);
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(24.0, 1.0));
        for role in [TableRule::Row, TableRule::Column] {
            let egui::Shape::Rect(shape) = management_table_rule_shape(rect, role) else {
                panic!("table rule must paint a filled rectangle");
            };
            assert_eq!((shape.rect, shape.fill), (rect, subtle));
        }
        for role in [SurfaceRole::Button, SurfaceRole::FieldAction] {
            assert_eq!(surface_palette(role, VisualState::Disabled).border, subtle);
        }
        assert_eq!(field_visual(VisualState::Disabled, TEXT).2.color, subtle);
        assert_eq!(border_ink(BorderRole::TableHeader), Color32::from_rgb(109, 107, 115));
        assert_eq!(border_ink(BorderRole::Focus), SELECTION);
    }
    #[test]
    fn checkbox_and_scroll_rail_roles_preserve_existing_visual_contract(){
        let selected=checkbox_palette(true,VisualState::Selected).unwrap();
        let hovered=checkbox_palette(true,VisualState::Hovered).unwrap();
        assert_eq!(selected.fill,CHECKBOX_CHECKED_BG);
        assert_eq!(selected.outline.color,BORDER);
        assert_eq!(selected.fill,RAISED);
        assert_eq!(selected.mark.color,BRIGHT);
        assert_eq!(hovered.outline.color,SELECTION);
        assert_eq!(selected.fill,hovered.fill);
        assert_eq!(selected.mark,hovered.mark);
        assert_eq!(selected.mark.color,CHECKBOX_CHECKED_MARK);
        assert!(checkbox_palette(false,VisualState::Normal).is_none());
        assert!(checkbox_palette(true,VisualState::Disabled).is_none());
        let standard=scroll_rail_geometry(ScrollRailRole::Standard);
        let table=scroll_rail_geometry(ScrollRailRole::Table);
        assert_eq!(standard.width,10.0);
        assert_eq!(standard.minimum_handle,44.0);
        assert_eq!((standard.inner_margin,standard.outer_margin),(SPACE_4,SPACE_4));
        assert_eq!(table.width,standard.width);
        assert_eq!(table.minimum_handle,standard.minimum_handle);
        assert_eq!((table.inner_margin,table.outer_margin),(0.0,0.0));
    }

    #[test]
    fn modal_shadow_is_paint_only_and_keeps_other_surfaces_flat(){
        let frame=crate::popup::modal_frame();
        let shadow=frame.shadow;
        assert_eq!(shadow.color,shadow_ink(156));
        assert_eq!(shadow.blur,28);
        for extent in [shadow.margin().left,shadow.margin().right,
            shadow.margin().top,shadow.margin().bottom]{
            assert!(extent>0.0 && extent<=MODAL_VIEWPORT_GUTTER);
        }
        for (w,h) in [(240.0,160.0),(440.0,360.0),(720.0,570.0)]{
            let content=egui::Rect::from_min_size(egui::pos2(40.0,40.0),egui::vec2(w,h));
            let flat=frame.shadow(egui::epaint::Shadow::NONE);
            assert_eq!(frame.outer_rect(content),flat.outer_rect(content));
            let egui::Shape::Vec(layers)=frame.paint(content) else {panic!("expected shadow and surface")};
            assert_eq!(layers.len(),2);
            assert_eq!(layers[0],egui::Shape::Rect(shadow.as_shape(frame.widget_rect(content),frame.corner_radius)));
            assert_eq!(layers[1],flat.paint(content));
        }
        for role in [SurfaceRole::Workspace,SurfaceRole::Inset,SurfaceRole::ModalSection,
            SurfaceRole::Section,SurfaceRole::Notice]{
            assert_eq!(role_surface_frame(role,VisualState::Normal,CONTROL_RADIUS).shadow,
                egui::epaint::Shadow::NONE);
        }
    }

    #[test]
    fn base_surfaces_preserve_approved_colors_and_borders(){
        assert_eq!(management_table_row_fill(0),Color32::from_rgb(25,25,27));
        assert_eq!(management_table_row_fill(1),Color32::from_rgb(30,30,32));
        assert_eq!(management_table_row_fill(2),Color32::from_rgb(25,25,27));
        for (role,fill,border) in [
            (SurfaceRole::Workspace,Color32::from_rgb(18,18,20),Color32::TRANSPARENT),
            (SurfaceRole::Header,Color32::from_rgb(21,21,23),Color32::TRANSPARENT),
            (SurfaceRole::Section,Color32::from_rgb(22,22,24),CARD_BORDER),
            (SurfaceRole::Summary,PANEL,BORDER),
            (SurfaceRole::Input,Color32::from_rgb(42,42,44),BORDER),
            (SurfaceRole::Inset,INPUT_INSET,DIVIDER),
            (SurfaceRole::Modal,Color32::from_rgb(22,22,24),BORDER),
            (SurfaceRole::ModalSection,MODAL_SECTION_BG,DIVIDER),
            (SurfaceRole::TableHeader,Color32::from_rgb(35,35,37),BORDER),
            (SurfaceRole::RaisedInset,RAISED,DIVIDER),
            (SurfaceRole::Notice,FLOATING_NOTICE_BG,BORDER),
        ]{
            assert_eq!(surface_palette(role,VisualState::Normal),SurfacePalette{fill,border});
            assert_eq!(role_surface_frame(role,VisualState::Normal,CONTROL_RADIUS).fill,fill);
        }
        assert_eq!(surface_palette(SurfaceRole::FieldAction,VisualState::Disabled),
            SurfacePalette{fill:DISABLED_ACTION_BG,border:DISABLED_ACTION_BORDER});
    }
    #[test]
    fn ink_purple_is_the_darkest_surface_and_controls_keep_their_depth(){
        let luminance=|color:Color32|{
            let srgb=|value:u8|{
                let channel=f64::from(value)/255.0;
                if channel<=0.04045{channel/12.92}else{((channel+0.055)/1.055).powf(2.4)}
            };
            0.2126*srgb(color.r())+0.7152*srgb(color.g())+0.0722*srgb(color.b())
        };
        let normal=VisualState::Normal;
        let fill=|role|surface_palette(role,normal).fill;
        let canvas=fill(SurfaceRole::Workspace);
        for role in [SurfaceRole::Header,SurfaceRole::Panel,SurfaceRole::Modal,SurfaceRole::TableHeader]{
            assert!(luminance(fill(role))>luminance(canvas));
        }
        let modal=fill(SurfaceRole::Modal);
        let input=fill(SurfaceRole::Input);
        let button=fill(SurfaceRole::Button);
        assert!(luminance(input)-luminance(modal)>0.010);
        assert!(luminance(button)-luminance(modal)>0.014);
        assert_eq!(button,fill(SurfaceRole::FieldAction));
        assert_eq!(button,button_visual(ButtonRole::Standard,normal,false).1);
        for surface in [modal,input,button]{
            assert!((luminance(SECONDARY)+0.05)/(luminance(surface)+0.05)>=4.5);
        }
    }
    #[test]
    fn navigation_levels_keep_approved_appearances_and_heights(){
        use ButtonRole::*;
        let cases: [(ButtonRole, f32, bool); 5] = [
            (Navigation,44.0,false),(ActiveNavigation,44.0,true),
            (ManagementTab,38.0,false),(ActiveManagementTab,38.0,true),(ActivePageTab,38.0,true),
        ];
        for (role,height,active) in cases{
            let fill=if active{Color32::from_rgb(0x32,0x49,0x62)}else{Color32::from_rgb(34,34,36)};
            let ink=Color32::from_gray(if active{0xED}else{0xCC});
            assert_eq!(button_visual(role,VisualState::Normal,false),(height,fill,ink,Stroke::NONE));
            assert_eq!(button_visual(role,VisualState::Disabled,false),
                (height,fill,Color32::from_gray(0x7C),Stroke::NONE));
        }
    }
    #[test]
    fn button_icon_and_field_states_preserve_shared_palette(){
        for role in [ButtonRole::Primary,ButtonRole::Progression,ButtonRole::Standard,ButtonRole::TableSecondary,
            ButtonRole::Emphasized,ButtonRole::Quiet,ButtonRole::Danger]{
            let (height,_,_,_)=button_visual(role,VisualState::Normal,false);
            let (disabled,fill,ink,stroke)=button_visual(role,VisualState::Disabled,false);
            assert_eq!(height,disabled);
            assert_eq!((fill,ink,stroke.color),(DISABLED_ACTION_BG,DISABLED_ACTION_TEXT,DISABLED_ACTION_BORDER));
        }
        assert_eq!(icon_ink(IconRole::SortIndicator,VisualState::Selected),SELECTION);
        assert_eq!(icon_ink(IconRole::SortIndicator,VisualState::Normal),MUTED);
        assert_eq!(icon_ink(IconRole::Interactive,VisualState::Hovered),TEXT);
        assert_eq!(icon_ink(IconRole::Interactive,VisualState::Normal),SECONDARY);
        assert_eq!(icon_ink(IconRole::Navigation,VisualState::Disabled),RECEPTION_RECIPIENT_NAV_DISABLED_ICON);
        assert_eq!(field_visual(VisualState::Normal,TEXT),(CONTROL_SURFACE,TEXT,Stroke::new(SOFT_DIVIDER_WIDTH,BORDER)));
        assert_eq!(field_visual(VisualState::Disabled,TEXT),(DISABLED_ACTION_BG,DISABLED_ACTION_TEXT,Stroke::new(FRAME_STROKE_WIDTH,DISABLED_ACTION_BORDER)));
    }
}

pub fn install(ctx: &egui::Context) {
    let mut style = (*ctx.style()).clone();
    style.visuals.dark_mode = true;
    style.visuals.panel_fill = surface_palette(SurfaceRole::Workspace,VisualState::Normal).fill;
    let modal=surface_palette(SurfaceRole::Modal,VisualState::Normal);
    style.visuals.window_fill = modal.fill;
    style.visuals.window_stroke = surface_stroke(modal.border);
    style.visuals.faint_bg_color = surface_palette(SurfaceRole::Button,VisualState::Normal).fill;
    style.visuals.extreme_bg_color = surface_palette(SurfaceRole::Input,VisualState::Normal).fill;
    style.visuals.override_text_color = Some(text_ink(TextRole::Value,TextState::Normal));
    style.visuals.widgets.noninteractive.bg_fill = surface_palette(SurfaceRole::Panel,VisualState::Normal).fill;
    style.visuals.widgets.inactive.bg_fill = surface_palette(SurfaceRole::Button,VisualState::Normal).fill;
    // Native egui controls, selectables, toggles and pop-up options inherit
    // the same clearly visible hover feedback as our authored buttons.
    // Keep hover blue distinct from committed orange order selection.
    crate::highlight_native::native_widgets(&mut style.visuals,crate::highlight_native::NativePalette{
        hover_fill:BUTTON_HOVER_BG,
        hover_outline:Stroke::new(BUTTON_HOVER_BORDER_WIDTH,SELECTION),
        hover_ink:text_ink(TextRole::Value,TextState::Normal),
        active_fill:surface_palette(SurfaceRole::Input,VisualState::Normal).fill,
        focus_outline:Stroke::new(BUTTON_HOVER_BORDER_WIDTH,SELECTION),
        selection_fill:SELECTION.linear_multiply(0.3),
        selection_outline:Stroke::new(SELECTION_STROKE_WIDTH,SELECTION),
    });
    style.visuals.widgets.noninteractive.bg_stroke = Stroke::new(FRAME_STROKE_WIDTH, BORDER);
    style.visuals.widgets.inactive.bg_stroke = Stroke::new(FRAME_STROKE_WIDTH, BORDER);
    style.spacing.item_spacing = Vec2::new(SPACING, SPACING);
    // Per-role horizontal padding is applied by action() below.
    style.spacing.button_padding = Vec2::new(SPACE_12, SPACE_8);
    ctx.set_style(style);
}

/// Screen-specific roles retain their approved appearance, but frame
/// construction and padding belong to the shared theme.
pub fn navigation_header_frame()->Frame{
    Frame::new().fill(surface_palette(SurfaceRole::Header,VisualState::Normal).fill)
        .inner_margin(egui::Margin { left: 0, right: HEADER_PADDING_X, top: 0, bottom: 0 })
}
/// One quiet surface for the entire navigation group.
pub(crate) fn navigation_strip_frame()->Frame{
    Frame::new().fill(RAISED).corner_radius(CONTROL_RADIUS)
        .inner_margin(egui::Margin::same(NAVIGATION_STRIP_INSET))
}
pub fn management_page_host_frame()->Frame{
    Frame::new().inner_margin(0)
}
/// Transparent heading inset, not a second card surface.
pub fn management_top_content_frame()->Frame{
    Frame::new().inner_margin(egui::Margin::symmetric(SECTION_PADDING as i8,0))
}
/// Base visual surface shared by cards and modal sections. Role wrappers
/// retain their approved radius, padding, fill and border color.
pub(crate) fn bordered_surface(fill:Color32,border:Color32,radius:u8)->Frame{
    Frame::new().fill(fill)
        .stroke(surface_stroke(border))
        .corner_radius(CornerRadius::same(radius))
}

fn surface_stroke(border:Color32)->Stroke{
    Stroke::new(FRAME_STROKE_WIDTH,border)
}

/// Fixed-rectangle surface: keep layout and hit geometry with the caller,
/// while the common surface owns the 1pt inside stroke.
pub(crate) fn paint_bordered_surface(
    painter:&egui::Painter,rect:egui::Rect,radius:impl Into<CornerRadius>,
    fill:Color32,border:Color32
){
    painter.rect(rect,radius,fill,surface_stroke(border),egui::StrokeKind::Inside);
}

/// Main window chrome shares the modal border palette. Overlay ordering
/// and physical pixel painting belong to their respective shared owners.
pub(crate) fn paint_main_window_outline(ctx:&egui::Context){
    crate::overlay::paint_main_window_outline(ctx,
        surface_palette(SurfaceRole::Modal,VisualState::Normal).border);
}

/// Finish a surface after painting its image or composite content.
pub(crate) fn paint_surface_outline(
    painter:&egui::Painter,rect:egui::Rect,radius:impl Into<CornerRadius>,border:Color32
){
    painter.rect_stroke(rect,radius,surface_stroke(border),egui::StrokeKind::Inside);
}

pub const MANAGEMENT_MASTER_TABLE_BOTTOM_PADDING:f32=SECTION_PADDING;

/// Management tables use a permanent, non-overlay scrollbar track.
/// Solid scrollbars remain visible while a list has overflow and never
/// collapse into a faint 2pt floating line when the pointer leaves.
/// Reserve the width in layout so row buttons do not sit underneath it.
/// The native rail begins at the first row's exact top edge: a 3pt top
/// inset left a visible break beneath the full-width fixed-header border.
/// Keep this zero for all management tables sharing that header role.
/// Table rails end at the body boundary. Card padding is independent.
#[cfg(test)]
pub const MANAGEMENT_TABLE_SCROLL_TRACK_BOTTOM_INSET:f32=0.0;
#[cfg(test)]
pub const MANAGEMENT_TABLE_SCROLL_RAIL_EXTENSION:f32=0.0;

/// Approved common outer gutter: 6pt on both horizontal sides (and
/// unchanged top/bottom). Shell and overlay geometry share this owner.
pub(crate) fn workspace_shell_margin() -> egui::Margin {
    egui::Margin::same(PANEL_GAP as i8)
}

/// Reception and management measure columns and the Kakao HWND inside
/// the same outer gutter; persisted ratios still refer to content width.
pub fn workspace_shell_frame() -> Frame {
    Frame::new()
        .fill(surface_palette(SurfaceRole::Workspace,VisualState::Normal).fill)
        .stroke(Stroke::NONE)
        .inner_margin(workspace_shell_margin())
}

/// The reserved KakaoTalk area is also workspace, whether connected or
/// empty. Preserve its full slot geometry for the native HWND docking.
pub fn kakao_slot_frame() -> Frame {
    Frame::new()
        // One palette level above the workspace canvas.
        // Only the Kakao reservation changes; native HWND geometry is intact.
        .fill(surface_palette(SurfaceRole::Panel,VisualState::Normal).fill)
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(0))
        .inner_margin(0)
}

/// Shared status notice palette. Color belongs to the entire card; no
/// shadow, glow, animation or hover-induced geometry is applied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReviewTone {
    Action,
    Info,
    Error,
    Complete,
}

pub(crate) const fn review_address_candidate_surface()->SurfacePalette{
    SurfacePalette{fill:Color32::from_rgb(27,25,22),border:Color32::from_rgb(73,64,54)}
}
pub(crate) const fn review_address_status_surface()->SurfacePalette{
    SurfacePalette{fill:Color32::from_rgb(51,39,25),border:AMBER_EDGE_QUIET}
}
pub(crate) const fn review_address_support_ink()->Color32{
    Color32::from_rgb(183,172,154)
}

impl ReviewTone {
    pub const fn palette(self) -> (Color32, Color32, Color32, Color32) {
        // Background, border, primary text, secondary text.
        match self {
            Self::Action => (
                ORANGE_EMPHASIS_BG, REQUIRED_REVIEW_BORDER,
                REQUIRED_REVIEW_TEXT, Color32::from_rgb(217,188,152),
            ),
            Self::Info => (
                Color32::from_rgb(25, 45, 64), Color32::from_rgb(88, 152, 218),
                BLUE_CARD_INK, Color32::from_rgb(144, 172, 199),
            ),
            Self::Error => (
                ERROR_BG, ERROR_BORDER,
                ERROR_TEXT, Color32::from_rgb(223, 165, 165),
            ),
            Self::Complete => (
                Color32::from_rgb(29, 53, 38), Color32::from_rgb(89, 167, 117),
                Color32::from_rgb(155, 221, 176), Color32::from_rgb(153, 197, 167),
            ),
        }
    }

    /// Reception card colors sampled from the approved HTML for action cards.
    /// Information cards use the same subdued contrast in a cool blue.
    pub(crate) const fn review_card_palette(self) -> (Color32, Color32, Color32, Color32) {
        match self {
            Self::Action => (AMBER_CARD, AMBER_EDGE_QUIET, AMBER_CARD_INK, AMBER_BODY_INK),
            Self::Info => (BLUE_CARD, BLUE_EDGE_QUIET, BLUE_CARD_INK, BLUE_BODY_INK),
            _ => self.palette(),
        }
    }

    pub const fn text_color(self) -> Color32 { self.palette().2 }
    pub fn detail_color(self) -> Color32 { self.palette().3 }
}

#[cfg(test)]
#[test]
fn review_action_and_one_touch_share_orange_palette(){
    let (background,border,text,detail)=ReviewTone::Action.palette();
    assert_eq!((background,border,text),(ONE_TOUCH_BG,ONE_TOUCH_BORDER,ONE_TOUCH_TEXT));
    assert_eq!(detail,Color32::from_rgb(217,188,152));
    assert_ne!(detail,text);
    assert_ne!(background,PANEL);
}

/// Table grid rules use a subdued boundary; headers keep their stronger outline.
#[derive(Clone,Copy)]
pub(crate) enum TableRule{Row,Column}
pub(crate) fn management_table_rule_shape(rect:egui::Rect,rule:TableRule)->egui::Shape{
    let ink=match rule{TableRule::Row=>MANAGEMENT_TABLE_ROW_RULE,TableRule::Column=>MANAGEMENT_TABLE_COLUMN_RULE};
    egui::Shape::rect_filled(rect,0.0,ink)
}
pub(crate) fn paint_management_table_rule(painter:&egui::Painter,rect:egui::Rect,rule:TableRule){
    painter.add(management_table_rule_shape(rect,rule));
}

/// Shared solid divider surface for horizontal and vertical rules.
pub(crate) fn paint_soft_rule(painter:&egui::Painter,rect:egui::Rect){
    painter.rect_filled(rect,0.0,DIVIDER);
}

/// Form columns use the same subdued boundary shade as table grid rules.
pub(crate) fn paint_form_grid_divider(painter:&egui::Painter,rect:egui::Rect){
    painter.rect_filled(rect,0.0,SUBTLE_BOUNDARY);
}

/// One soft horizontal rule. The reserved rectangle and painted surface
/// coincide: no centered stroke protrudes into the preceding row.
pub fn soft_rule(ui:&mut Ui)->egui::Rect{
    let (rect,_)=ui.shared_allocate_exact_size(
        Vec2::new(ui.available_width(),SOFT_DIVIDER_WIDTH),egui::Sense::hover()
    );
    paint_soft_rule(ui.painter(),rect);
    rect
}

#[cfg(test)]
mod management_primary_card_geometry_tests {
    use super::*;

    #[test]
    fn approved_master_table_specs_preserve_columns_and_spare_space() {
        let freight = FREIGHT_ASSIGNMENT_MASTER_TABLE;
        let history = ORDER_HISTORY_MASTER_TABLE;
        assert_eq!(freight.min_width,962.0);
        assert_eq!(history.min_width,1270.0);
        assert_eq!(FREIGHT_RATE_TABLE_MIN_WIDTH,1265.0);
        // Column minima include N-1 of the standard 8pt gaps.
        let freight_min: f32 = freight.base_columns.iter().sum::<f32>()
            + (freight.base_columns.len() - 1) as f32 * FREIGHT_ASSIGNMENT_COL_GAP;
        let history_min: f32 = history.base_columns.iter().sum::<f32>()
            + (history.base_columns.len() - 1) as f32 * SPACE_8;
        assert!((freight_min - freight.min_width).abs() < 0.01);
        assert!((history_min - history.min_width).abs() < 0.01);
        assert!((freight.growth_shares.iter().sum::<f32>() - 1.0).abs() < 0.01);
        assert!((history.growth_shares.iter().sum::<f32>() - 1.0).abs() < 0.01);
        let freight_wide = freight.widths_for(freight.min_width + 100.0);
        assert!((freight_wide[1] - 266.0).abs() < 0.01);
        assert!((freight_wide[3] - 294.0).abs() < 0.01);
        let history_wide = history.widths_for(history.min_width + 100.0);
        // Keep the widened action column and preserve the table’s growth policy.
        assert!((history_wide[2] - 304.0).abs() < 0.01);
        assert_eq!(history.base_columns[2]+history.base_columns[5],428.0);
        assert_eq!(history_wide[5],224.0);
        assert_eq!(history_wide[6],276.0);
        assert_eq!(freight.row_policy, ManagementMasterRowPolicy::Fixed);
        assert_eq!(history.row_policy, ManagementMasterRowPolicy::ExpandableDetails);
        assert_eq!(freight.toolbar_policy, ManagementMasterToolbarPolicy::SingleLine);
        assert_eq!(history.toolbar_policy, ManagementMasterToolbarPolicy::ResponsiveDateWrap);
    }

    #[test]
    fn order_history_payment_heading_fits_all_sort_states(){
        let ctx=crate::ui_test_support::test_context();
        let _=ctx.run(egui::RawInput::default(),|ctx|{
            egui::CentralPanel::default().show(ctx,|ui|{
                let width=ORDER_HISTORY_MASTER_TABLE.base_columns[5];
                for mark in ["↕","▲","▼"]{
                    let heading=format!("입금 확인 일시 {mark}");
                    let galley=crate::typography::management_table_header_galley(ui,&heading);
                    assert!(galley.size().x+12.0<=width,
                        "payment heading {heading:?} width={} column={width}",galley.size().x);
                }
            });
        });
    }

    #[test]
    fn standard_workspace_matches_freight_primary_card_anchor() {
        // Independent approved reference: the former 214pt anchor gains
        // 12pt from the 308th-round header/content gap (12 -> 24pt).
        assert!((management_primary_card_top_offset(1200.0)-226.0).abs()<0.01);
    }

    #[test]
    fn narrower_workspaces_reserve_space_for_wrapped_freight_kpis() {
        // Each additional 80pt KPI row adds its 8pt gap. The approved
        // header change is applied once, not once per wrapped row.
        assert!((management_primary_card_top_offset(650.0)-314.0).abs()<0.01);
        assert!((management_primary_card_top_offset(250.0)-490.0).abs()<0.01);
        // A 950pt pane fits four cards before the 12pt + 12pt page inset,
        // but only three inside it; reserve the wrapped second row.
        assert!((management_primary_card_top_offset(950.0)-314.0).abs()<0.01);
        assert!((management_primary_card_top_offset(968.0)-226.0).abs()<0.01);
    }
}



// Domain status palettes: screens choose a semantic state; the theme owns ink.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) enum SaleStatusRole { Selling, SoldOut, Preparing, Stopped }
pub(crate) const fn sale_status_ink(role:SaleStatusRole)->Color32 {
    match role {
        SaleStatusRole::Selling=>SALE_STATUS_SELLING,
        SaleStatusRole::SoldOut=>SALE_STATUS_SOLD_OUT,
        SaleStatusRole::Preparing=>SALE_STATUS_PREPARING,
        SaleStatusRole::Stopped=>SALE_STATUS_STOPPED,
    }
}

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) enum ClientTierRole { Wholesale, Semi, Retail, Special, Price4, Price5, Unclassified }
pub(crate) const fn client_tier_palette(role:ClientTierRole)->(Color32,Color32) {
    match role {
        ClientTierRole::Wholesale=>(CLIENT_TIER_WHOLESALE_BG,CLIENT_TIER_WHOLESALE_TEXT),
        ClientTierRole::Semi=>(CLIENT_TIER_SEMI_BG,CLIENT_TIER_SEMI_TEXT),
        ClientTierRole::Retail=>(CLIENT_TIER_RETAIL_BG,CLIENT_TIER_RETAIL_TEXT),
        ClientTierRole::Special=>(CLIENT_TIER_SPECIAL_BG,CLIENT_TIER_SPECIAL_TEXT),
        ClientTierRole::Price4=>(CLIENT_TIER_PRICE4_BG,CLIENT_TIER_PRICE4_TEXT),
        ClientTierRole::Price5=>(CLIENT_TIER_PRICE5_BG,CLIENT_TIER_PRICE5_TEXT),
        ClientTierRole::Unclassified=>(
            surface_palette(SurfaceRole::Button,VisualState::Normal).fill,
            text_ink(TextRole::Label,TextState::Normal)),
    }
}

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) enum WorkflowSignalRole { Empty, Done, Current, Pending }
pub(crate) const fn workflow_signal_colors(role:WorkflowSignalRole)->(Color32,Color32) {
    match role {
        WorkflowSignalRole::Empty=>(WORKFLOW_SIGNAL_EMPTY,WORKFLOW_SIGNAL_EMPTY_BORDER),
        WorkflowSignalRole::Done=>(WORKFLOW_SIGNAL_DONE,WORKFLOW_SIGNAL_DONE_BORDER),
        WorkflowSignalRole::Current=>(WORKFLOW_SIGNAL_CURRENT,WORKFLOW_SIGNAL_CURRENT_BORDER),
        WorkflowSignalRole::Pending=>(WORKFLOW_SIGNAL_PENDING,WORKFLOW_SIGNAL_PENDING_BORDER),
    }
}

#[cfg(test)]
mod semantic_status_palette_tests {
    use super::*;
    #[test]
    fn domain_palettes_keep_existing_color_values() {
        assert_eq!(sale_status_ink(SaleStatusRole::Selling), Color32::from_rgb(123,207,148));
        assert_eq!(sale_status_ink(SaleStatusRole::SoldOut), Color32::from_rgb(231,122,120));
        assert_eq!(sale_status_ink(SaleStatusRole::Preparing), Color32::from_rgb(228,195,104));
        assert_eq!(sale_status_ink(SaleStatusRole::Stopped), Color32::from_rgb(145,145,145));
        for (role, fill, ink) in [
            (ClientTierRole::Wholesale, CLIENT_TIER_WHOLESALE_BG, CLIENT_TIER_WHOLESALE_TEXT),
            (ClientTierRole::Semi, CLIENT_TIER_SEMI_BG, CLIENT_TIER_SEMI_TEXT),
            (ClientTierRole::Retail, CLIENT_TIER_RETAIL_BG, CLIENT_TIER_RETAIL_TEXT),
            (ClientTierRole::Special, CLIENT_TIER_SPECIAL_BG, CLIENT_TIER_SPECIAL_TEXT),
        ] { assert_eq!(client_tier_palette(role),(fill,ink)); }
        assert_eq!(client_tier_palette(ClientTierRole::Unclassified),(
            surface_palette(SurfaceRole::Button,VisualState::Normal).fill,
            text_ink(TextRole::Label,TextState::Normal)));
        for (role, fill, border) in [
            (WorkflowSignalRole::Empty,WORKFLOW_SIGNAL_EMPTY,WORKFLOW_SIGNAL_EMPTY_BORDER),
            (WorkflowSignalRole::Done,WORKFLOW_SIGNAL_DONE,WORKFLOW_SIGNAL_DONE_BORDER),
            (WorkflowSignalRole::Current,WORKFLOW_SIGNAL_CURRENT,WORKFLOW_SIGNAL_CURRENT_BORDER),
            (WorkflowSignalRole::Pending,WORKFLOW_SIGNAL_PENDING,WORKFLOW_SIGNAL_PENDING_BORDER),
        ] { assert_eq!(workflow_signal_colors(role),(fill,border)); }
    }
}


// Semantic palettes shared by source rendering and linked destinations.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) struct TextSurfacePalette {
    pub fill:Color32,
    pub text:Color32,
    pub border:Color32,
}

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) enum SourceBlockRole { Recognized, Context, ManualUnassigned, ManualClassified }

pub(crate) const fn source_block_palette(role:SourceBlockRole)->TextSurfacePalette {
    let (fill,text,border)=match role {
        SourceBlockRole::Recognized=>(SOURCE_BLOCK_FILL,TEXT,SOURCE_RECOGNIZED_BORDER),
        SourceBlockRole::Context=>(SOURCE_CONTEXT_FILL,TEXT,SOURCE_RECOGNIZED_BORDER),
        SourceBlockRole::ManualUnassigned=>(MANUAL_SOURCE_UNASSIGNED_FILL,MANUAL_SOURCE_UNASSIGNED_TEXT,MANUAL_SOURCE_UNASSIGNED_BORDER),
        SourceBlockRole::ManualClassified=>(MANUAL_SOURCE_CLASSIFIED_FILL,MANUAL_SOURCE_CLASSIFIED_TEXT,MANUAL_SOURCE_CLASSIFIED_BORDER),
    };
    TextSurfacePalette{fill,text,border}
}

pub(crate) const fn linked_preview_palette()->TextSurfacePalette {
    TextSurfacePalette{fill:LINKED_PREVIEW_BG,text:LINKED_PREVIEW_TEXT,border:LINKED_PREVIEW_BORDER}
}

#[cfg(test)]
mod source_palette_tests {
    use super::*;
    #[test]
    fn source_and_linked_palettes_preserve_approved_ink() {
        let linked=linked_preview_palette();
        assert_eq!((linked.fill,linked.text,linked.border),(
            Color32::from_rgb(23,67,109),Color32::from_rgb(234,244,255),Color32::from_rgb(117,181,255)));
        let recognized=source_block_palette(SourceBlockRole::Recognized);
        let context=source_block_palette(SourceBlockRole::Context);
        assert_eq!(recognized.fill,Color32::from_gray(66));
        assert_eq!(context.fill,Color32::from_gray(73));
        assert_eq!(recognized.border,Color32::from_gray(96));
        let unassigned=source_block_palette(SourceBlockRole::ManualUnassigned);
        assert_eq!((unassigned.fill,unassigned.text,unassigned.border),(
            Color32::from_gray(214),Color32::from_gray(23),Color32::from_gray(214)));
        let classified=source_block_palette(SourceBlockRole::ManualClassified);
        assert_eq!((classified.fill,classified.text,classified.border),(
            Color32::from_gray(48),Color32::from_gray(232),Color32::from_gray(96)));
    }
}


#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) enum CategoryInkRole { Current, Ancestor, Separator }

pub(crate) const fn category_ink(role:CategoryInkRole)->Color32 {
    match role {
        CategoryInkRole::Current=>CATALOG_TREE_SELECTED_INK,
        CategoryInkRole::Ancestor=>CATEGORY_EXPLORER_ANCESTOR_INK,
        CategoryInkRole::Separator=>CATEGORY_EXPLORER_SEPARATOR_INK,
    }
}

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) enum KakaoIconPart { Background, Bubble }

pub(crate) const fn kakao_icon_ink(part:KakaoIconPart)->Color32 {
    match part {
        KakaoIconPart::Background=>KAKAO_ICON_YELLOW,
        KakaoIconPart::Bubble=>KAKAO_ICON_INK,
    }
}

#[cfg(test)]
mod icon_role_color_tests {
    use super::*;
    #[test]
    fn category_and_kakao_roles_keep_existing_colors() {
        assert_eq!(category_ink(CategoryInkRole::Current),Color32::from_rgb(255,228,188));
        assert_eq!(category_ink(CategoryInkRole::Ancestor),Color32::from_gray(153));
        assert_eq!(category_ink(CategoryInkRole::Separator),Color32::from_gray(110));
        assert_eq!(kakao_icon_ink(KakaoIconPart::Background),Color32::from_rgb(254,229,0));
        assert_eq!(kakao_icon_ink(KakaoIconPart::Bubble),Color32::from_rgb(40,35,36));
    }
}


#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) enum WorkflowTextRole { SelectedRow, Vat }

pub(crate) const fn workflow_text_ink(role:WorkflowTextRole)->Color32 {
    match role {
        WorkflowTextRole::SelectedRow=>WORKFLOW_SELECTED_ROW_TEXT,
        WorkflowTextRole::Vat=>WORKFLOW_VAT_TEXT,
    }
}

#[cfg(test)]
mod workflow_role_color_tests {
    use super::*;
    #[test]
    fn workflow_and_reception_surface_roles_preserve_existing_colors() {
        let normal=VisualState::Normal;
        let selected=VisualState::Selected;
        let card=surface_palette(SurfaceRole::WorkflowCard,normal);
        assert_eq!((card.fill,card.border),(Color32::from_rgb(30,30,32),Color32::from_rgb(65,64,71)));
        assert_eq!(workflow_card_palette(true,false).border,AMBER_EDGE_QUIET);
        assert_eq!(workflow_card_palette(false,true).border,BLUE_EDGE_QUIET);
        assert_ne!(workflow_card_palette(true,false).fill,card.fill);
        assert_ne!(workflow_card_palette(false,true).fill,card.fill);
        assert_eq!(surface_palette(SurfaceRole::WorkflowSignalBlock,normal),card);
        let detail=surface_palette(SurfaceRole::WorkflowDetailRow,normal);
        assert_eq!((detail.fill,detail.border),(Color32::from_rgb(22,22,24),Color32::from_rgb(65,64,71)));
        assert_eq!(surface_palette(SurfaceRole::WorkflowDetailRow,selected).border,Color32::TRANSPARENT);
        let summary=surface_palette(SurfaceRole::ReceptionClientSummary,normal);
        assert_eq!((summary.fill,summary.border),(Color32::from_rgb(26,26,28),Color32::from_rgb(65,64,71)));
        assert_eq!(surface_palette(SurfaceRole::NavigationSegment,VisualState::Disabled).fill,
            Color32::from_rgb(22,22,24));
        assert_eq!(workflow_text_ink(WorkflowTextRole::SelectedRow),Color32::from_rgb(244,214,162));
        assert_eq!(workflow_text_ink(WorkflowTextRole::Vat),Color32::from_rgb(185,215,246));
    }
}


#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) struct OneTouchPalette {
    pub fill:Color32,
    pub text:Color32,
    pub border:Color32,
    pub tint:Color32,
}

pub(crate) const fn one_touch_palette()->OneTouchPalette {
    OneTouchPalette{fill:ONE_TOUCH_BG,text:ONE_TOUCH_TEXT,border:ONE_TOUCH_BORDER,tint:ONE_TOUCH_TINT}
}

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) enum ManagementOptionState { Selected, Hovered }

pub(crate) const fn management_option_fill(state:ManagementOptionState)->Color32 {
    match state {
        ManagementOptionState::Selected=>MANAGEMENT_DROPDOWN_SELECTED_BG,
        ManagementOptionState::Hovered=>MANAGEMENT_DROPDOWN_HOVER_BG,
    }
}

#[cfg(test)]
mod action_role_color_tests {
    use super::*;
    #[test]
    fn one_touch_and_management_options_keep_approved_colors() {
        let action=one_touch_palette();
        assert_eq!((action.fill,action.text,action.border),(
            Color32::from_rgb(59,43,27),Color32::from_rgb(255,228,188),Color32::from_rgb(245,158,11)));
        assert_eq!(action.tint,Color32::from_rgba_unmultiplied_const(245,158,11,18));
        assert_eq!(management_option_fill(ManagementOptionState::Selected),Color32::from_rgb(59,43,27));
        assert_eq!(management_option_fill(ManagementOptionState::Hovered),Color32::from_rgb(57,91,118));
    }
}


// Shared interaction colors. The highlight owner retains stroke widths,
// geometry and precedence; the theme owns only the approved color values.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) struct HoverPalette {
    pub overlay:Color32,
    pub row_fill:Color32,
    pub light_fill:Color32,
    pub light_border:Color32,
}

pub(crate) const fn hover_palette()->HoverPalette {
    HoverPalette{overlay:BUTTON_HOVER_TINT,row_fill:TABLE_ROW_HOVER_BG,
        light_fill:BUTTON_HOVER_LIGHT_BG,light_border:BUTTON_HOVER_LIGHT_BORDER}
}

pub(crate) const fn selected_palette()->TextSurfacePalette {
    TextSurfacePalette{fill:ORANGE_EMPHASIS_BG,text:ORANGE_EMPHASIS_TEXT,border:SELECTED_ORDER}
}

pub(crate) const fn required_input_palette()->SurfacePalette {
    SurfacePalette{fill:REQUIRED_INPUT_TINT,border:REQUIRED_INPUT_BORDER}
}

pub(crate) const fn drop_target_tint()->Color32 { MANUAL_ASSIGNMENT_TINT }

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) enum MessageInkRole { Success, Danger, Error }

pub(crate) const fn message_ink(role:MessageInkRole)->Color32 {
    match role {
        MessageInkRole::Success=>SUCCESS,
        MessageInkRole::Danger=>DANGER,
        MessageInkRole::Error=>ERROR_TEXT,
    }
}

/// The primary light action's surface and foreground. This is not image tint.
pub(crate) const fn primary_action_colors()->(Color32,Color32) {
    (PRIMARY_ACTION_FILL,BRIGHT_TEXT)
}

#[cfg(test)]
mod final_color_role_tests {
    use super::*;
    #[test]
    fn navigation_selection_shares_one_fill_across_all_navigation_tabs(){
        let visual=|role|button_visual(role,VisualState::Normal,false);
        assert_eq!(visual(ButtonRole::ActiveNavigation).1,ACTIVE_NAVIGATION_BG);
        assert_eq!(visual(ButtonRole::Navigation).1,RAISED);
        assert_eq!(visual(ButtonRole::ActiveManagementTab).1,ACTIVE_NAVIGATION_BG);
        assert_eq!(visual(ButtonRole::ActivePageTab).1,ACTIVE_NAVIGATION_BG);
        assert_eq!(visual(ButtonRole::ActiveNavigation).1,visual(ButtonRole::ActivePageTab).1);
        assert_eq!(ACTIVE_NAVIGATION_BG,Color32::from_rgb(0x32,0x49,0x62));
        assert_eq!(visual(ButtonRole::ActivePageTab).1,visual(ButtonRole::ActiveManagementTab).1);
        let general=visual(ButtonRole::ActiveManagementTab);
        let page=visual(ButtonRole::ActivePageTab);
        assert_eq!((page.0,page.2,page.3),(general.0,general.2,general.3));
        assert_ne!(visual(ButtonRole::ActiveNavigation).1,linked_preview_palette().fill);
    }
    #[test]
    fn review_and_workflow_share_card_fills_and_edges_for_both_tones(){
        let action=ReviewTone::Action.review_card_palette();
        let info=ReviewTone::Info.review_card_palette();
        let selected=workflow_card_palette(true,false);
        let preview=workflow_card_palette(false,true);
        assert_eq!(selected.fill,action.0);
        assert_eq!(preview.fill,info.0);
        assert_ne!(selected.fill,preview.fill);
        assert_eq!(selected.border,action.1);
        assert_eq!(preview.border,info.1);
        assert_ne!(selected.border,preview.border);
        assert_ne!(selected.border,one_touch_palette().border);
        assert_ne!(preview.border,linked_preview_palette().border);
        assert_ne!(preview.border,border_ink(BorderRole::Focus));
        assert_eq!(review_address_status_surface().border,action.1);
    }

    #[test]
    fn interaction_and_message_roles_preserve_the_existing_palette() {
        let hover=hover_palette();
        assert_eq!(hover.row_fill,Color32::from_rgb(0x29,0x37,0x48));
        assert_eq!(hover.overlay,Color32::from_rgba_unmultiplied_const(117,181,255,66));
        assert_eq!(hover.light_fill,Color32::from_rgb(143,197,255));
        assert_eq!(hover.light_border,Color32::from_rgb(35,103,174));
        let selected=selected_palette();
        assert_eq!((selected.fill,selected.text,selected.border),(Color32::from_rgb(59,43,27),
            Color32::from_rgb(255,228,188),Color32::from_rgb(245,158,11)));
        let required=required_input_palette();
        assert_eq!(required.fill,Color32::from_rgba_unmultiplied_const(199,107,107,18));
        assert_eq!(required.border,Color32::from_rgb(199,107,107));
        assert_eq!(drop_target_tint(),Color32::from_rgba_unmultiplied_const(117,181,255,20));
        assert_eq!(message_ink(MessageInkRole::Success),Color32::from_rgb(169,218,181));
        assert_eq!(message_ink(MessageInkRole::Danger),Color32::from_rgb(255,180,180));
        assert_eq!(message_ink(MessageInkRole::Error),Color32::from_rgb(240,160,160));
        assert_eq!(primary_action_colors(),(Color32::WHITE,Color32::from_gray(23)));
        assert_eq!(border_ink(BorderRole::TableHeader),Color32::from_rgb(109,107,115));
        assert_eq!(border_ink(BorderRole::TreeGuide),Color32::from_rgb(74,74,74));
    }
}
