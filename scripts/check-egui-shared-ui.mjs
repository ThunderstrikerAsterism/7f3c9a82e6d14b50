#!/usr/bin/env node
import { readdirSync, readFileSync } from "node:fs";
import { execFileSync } from "node:child_process";
import { resolve, relative } from "node:path";
import { fileURLToPath } from "node:url";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { tokenizeRust } from "./check-egui-state-layout.mjs";

// Reviewed compact record/menu/footer dividers; not structural section lines.
// Fingerprints are scoped to file + function + UI argument, not line number.
// A new use needs an explicit review; removing a use does not require approval.
const compact = new Map(Object.entries({
  "main.rs:show_workflow_dialog:list":1,
  "order_history_detail.rs:payment_panel:ui":1,
  "category_dropdown.rs:menu_body:menu":1,
  "category_dropdown.rs:explorer_body:menu":1, // existing picker divider moved into shared body
  "navigation.rs:date_calendar:calendar":1
}));
const scrollConstructors = ["vertical","horizontal","both","new","neither"];
const headerScreens = new Set(["product_manager.rs","excel_manager.rs",
  "daily_settlement_manager.rs","order_history_manager.rs","freight_manager.rs"]);
// Table geometry and painting belong to the shared layer.
// Exceptions identify an exact call and occurrence limit, never a whole function.
const tableScreens = new Set([...headerScreens,"client_manager.rs",
  "client_chooser.rs","product_excel_ui.rs"]);
const retiredTable = new Set(["ManagementRowRule","management_row_striped",
  "management_row_impl","management_readonly_table_aligned",
  "paint_management_table_column_rule","paint_column_dividers",
  "manual_table_cell","manual_table_heading","manual_linked_table_editor",
  "management_sticky_table_header_after_inset","management_table_outline_rect","management_master_header_finish",
  "apply_table_row_colors","management_readonly_table_row_advance","management_readonly_table_content_width"]);
const tablePaintMethods = new Set(["rect_filled","rect_stroke","rect",
  "line_segment","hline","vline"]);
const paintExceptions = [
  // These pre-existing non-table surfaces occur in mixed-purpose files.
  // Keep each exact call and occurrence count; never exempt an entire screen.
  ["main.rs","show_ocr_review",1,
    "rect_filled(image_view_rect,egui::CornerRadius{nw:0,ne:0,sw:inner_radius,se:0},theme::surface_palette(theme::SurfaceRole::Workspace,theme::VisualState::Normal).fill)"],
  ["main.rs","show_ocr_review",1,
    "rect_filled(text_view_rect,egui::CornerRadius{nw:0,ne:0,sw:0,se:inner_radius},theme::surface_palette(theme::SurfaceRole::Input,theme::VisualState::Normal).fill)"],
  ["main.rs","show_ocr_review",1,
    "paint_surface_outline(line.painter(),image.rect,0.0,edge)"],
  ["main.rs","source_section",1,
    "rect_filled(body_rect,0.0,theme::surface_palette(theme::SurfaceRole::Workspace,theme::VisualState::Normal).fill)"],

  // History branch glyphs and date navigation, not table dividers.
  ["order_history_manager.rs","paint_history_branch",1,
    "line_segment([egui::pos2(x,center),egui::pos2(x,row_rect.bottom())],stroke)"],
  ["order_history_manager.rs","paint_history_branch",1,
    "line_segment([egui::pos2(x,row_rect.top()),egui::pos2(x,row_rect.bottom())],stroke)"],
  ["order_history_manager.rs","paint_history_branch",2,
    "line_segment([egui::pos2(x,center),egui::pos2(tip,center)],stroke)"],
  ["order_history_manager.rs","paint_history_branch",1,
    "line_segment([egui::pos2(x,row_rect.top()),egui::pos2(x,center)],stroke)"],
  ["order_history_manager.rs","range_date_picker_rtl",1,
    "line_segment([egui::pos2(x,inner.top()+4.0),egui::pos2(x,inner.bottom()-4.0)],Stroke::new(theme::SOFT_DIVIDER_WIDTH,theme::border_ink(theme::BorderRole::Divider)))"],
];
const normalized = source=>tokenizeRust(source).map(t=>t.kind==="literal"?"<literal>":t.v).join(" ");
const paintAllowance = new Map(paintExceptions.map(([file,fn,count,call])=>
  [file+":"+fn+":"+normalized(call),count]));
const masterContract = {
  show:1,fixed_rows:1,fixed_row:1,fixed_row_rect:1,
  management_table_cells:1,header_columns:1,heading:1,sort_clicked:1,
};
const {fixed_rows: _fixedRows,...masterOtherCalls}=masterContract;
const snapshotMasterContract={...masterOtherCalls,fixed_rows_snapshot:1};
const tableContracts = {
  "product_manager.rs:show_catalog_surface":snapshotMasterContract,
  "freight_manager.rs:show_groups":masterContract,
  "freight_manager.rs:show_rates":masterContract,
  "freight_manager.rs:freight_history_table":masterContract,
  "excel_manager.rs:table":snapshotMasterContract,
  "daily_settlement_manager.rs:report_table":snapshotMasterContract,
  "order_history_manager.rs:show_page":{show:1,variable_rows_snapshot:1,history_row:1,
    management_table_cells:1,header_columns:1,heading:1,sort_clicked:1},
  "order_history_manager.rs:draw_line":{management_table_cells:1},
  "order_history_manager.rs:history_line_height":{shipment_detail_product_galley:1,shipment_detail_block_height:1},
  // Check the common layer itself: a wrapper must still delegate to the
  // original master, rather than merely retaining the expected name.
  "composite_workflow.rs:workflow_shipment_row":{
    shipment_detail_product_galley:2,paint_shipment_detail_surface:1,paint_table_galley:4
  },
  "client_manager.rs:show_page":{show:1,fixed_rows_snapshot:1,row_scope:1,management_row_with_tags:1,management_client_header_with_tags:1},
  "client_chooser.rs:show":{show:1,fixed_rows:1,row_scope:1,management_row:1,management_client_header:1},
  "alias_manager.rs:show_page":{registry_table:1,registry_cell:4,registry_row_hit:1},
  "brand_manager.rs:show_page":{registry_table:1,registry_cell:2,registry_row_hit:1},
  "model_group_manager.rs:show_page":{registry_table:1,registry_cell:4,registry_row_hit:1},
  "model_group_manager.rs:show_editor":{registry_table:1,registry_cell:3,registry_actions:1},
  "product_manager.rs:show_detail":{management_readonly_table:1},
  "product_excel_ui.rs:show_review":{management_readonly_table:1},
  "freight_manager.rs:group_rate_dialog":{registry_table_min_rows:1,registry_cell:1},
  "freight_manager.rs:rate_worksheet":{registry_table_min_rows:1,registry_cell:1},
};
// Verify the shared renderer itself, not just the calls in screens.
// Removing a required delegation fails even if the public API is unchanged.
const tableOwnerContracts = {
  "table/mod.rs:history_detail_geometry":{shipment_detail_cells:1},
  "table/mod.rs:history_detail_product_text":{shipment_detail_product_galley:1,paint_shipment_detail_products:1},
  "table/mod.rs:shipment_detail_cells":{management_table_cells:1,shipment_detail_content:1},
  "table/mod.rs:paint_shipment_detail_products":{paint_table_galley:1},
  "table/mod.rs:show":{"TableGeometry::new":1,".paint":1,"GridEdgeCapture::begin":1,".finish":1},
  "table/mod.rs:registry_table":{registry_table_inner:1},
  "table/mod.rs:registry_table_min_rows":{registry_table_inner:1,".max":1},
  "table/mod.rs:registry_table_inner":{show:1,management_table_cells:1,header_columns:1,heading:1,fixed_rows_with_minimum_height:1,fixed_row_rect:1,fixed_row:1},
  "table/mod.rs:registry_cell":{paint_management_text_cell:1},
  "table/mod.rs:inline":{finish_inline:1,"GridEdgeCapture::direct":1},
  "table/mod.rs:finish_inline":{finish:1},
  "table/mod.rs:finish":{outline_bounds:1,paint_frame:1},
  "table/mod.rs:TableGeometry::new":{outline_bounds:1},
  "table/mod.rs:TableGeometry::paint":{paint_frame:1,paint_rail_separator:1},
  "table/mod.rs:ReceptionInlineRail::paint":{paint_frame_with_painter:1,paint_rail_separator:1},
  "table/mod.rs:paint_rail_separator":{".rect_filled":1},
  "table/mod.rs:row_scope":{".restrict_shared_clip":1},
  "table/mod.rs:paint_frame":{paint_frame_with_painter:1},
  "table/mod.rs:paint_frame_with_painter":{".rect_stroke":1,".with_shared_clip":1},
  "table/mod.rs:strict_viewport_clip":{".intersect":1},
  "table/mod.rs:virtual_fixed_rows":{strict_viewport_clip:1,".restrict_shared_clip":1,management_table_row_body:2},
  "table/mod.rs:header_begin":{".rect_filled":1},
  "table/mod.rs:header_finish":{".rect_filled":1},
  "table/mod.rs:master_header_begin":{header_begin:1},
  "table/mod.rs:fixed_row":{row_scope:1,management_table_cells:1,
    paint_management_row_surface:1,management_table_column_rules:1,
    paint_management_row_edge:1,body_column_region:1},
  "table/mod.rs:history_row":{row_scope:1,management_table_cells:1,
    paint_management_row_surface:1,management_table_column_rules:1,
    paint_management_row_edge:1,paint_shipment_detail_surface:1,body_column_region:1},
  "table/mod.rs:header_columns":{master_header_begin:1,management_table_column_rules:1,header_finish:1},
  "table/mod.rs:management_table_column_rules":{management_master_column_rules:1},
  "table/mod.rs:paint_management_table_row_background":{"theme::management_table_row_fill":1,".rect_filled":1},
  "table/mod.rs:minimum_width":{column_span:1},
  "table/mod.rs:widths":{column_span:1},
  "table/mod.rs:management_readonly_table":{column_span:1},
  "table/mod.rs:paint_management_table_row_rule":{"theme::paint_management_table_rule":1},
  "table/mod.rs:management_master_column_rules":{paint_grid_rule:1},
  "table/mod.rs:paint_management_row_edge":{paint_grid_rule:1},
  "table/mod.rs:paint_grid_rule":{"theme::paint_management_table_rule":1,".add":1},
  "table/mod.rs:fixed_rows":{fixed_rows_snapshot:1},
  "table/mod.rs:fixed_rows_snapshot":{fixed_rows_with_minimum_height:1},
  "table/mod.rs:fixed_rows_with_minimum_height":{viewport_scroll:1,virtual_fixed_rows:1,"ScrollCapture::begin":1,".finish":1,"TableScrollOutput::measured":1},
  "table/mod.rs:variable_rows_snapshot":{viewport_scroll:1,management_table_row_body:1,strict_viewport_clip:1,".restrict_shared_clip":1,"ScrollCapture::begin":1,".finish":1,"TableScrollOutput::measured":1},
  "table/mod.rs:viewport_scroll":{management_fixed_table_scroll_area:1},
};
// List entry points are classified once for both ownership checks.
const managedTableEntries = ["fixed_rows","fixed_rows_snapshot","variable_rows","variable_rows_snapshot",
  "fixed_row","history_row","header_columns","registry_table","registry_table_min_rows","registry_table_reserved_rows","registry_table_reserved_rows_with_budget","management_readonly_table"];
const tableOnlyCalls = new Set([...managedTableEntries,"show","fixed_row_rect","heading","sort_clicked","row_scope",
  "registry_cell","registry_actions","registry_row_hit","master_header_begin","header_finish"]);
const tableMarkers = new Set([...managedTableEntries,"management_table_cells","management_table_column_rules",
  "management_row","shipment_detail_cells"]);
const restrictedRowPaint = new Map([
  ["paint_management_table_row_background",new Set()],
  ["paint_management_row_surface",new Set(["composite_client.rs:management_row_with_tags"])],
  ["paint_management_row_edge",new Set(["composite_client.rs:management_row_with_tags"])],
  ["paint_management_table_row_rule",new Set(["composite_reception.rs:reception_item_row_inner","ui_layout.rs:search_result_row"])],
  ["management_table_row_body",new Set()],
]);
const componentContractCalls = new Set(Object.entries(tableContracts)
  .filter(([scope])=>scope.startsWith("composite_workflow.rs:"))
  .flatMap(([,entries])=>Object.keys(entries)));

// Fixed workflow actions must be rendered by components::workflow_fixed_action.
// Existing non-button painting is reviewed by exact function/call/count.
const workflowPaintMethods = new Set(["rect_filled","rect_stroke","rect","line_segment","hline","vline","circle_filled","circle_stroke","galley","text","layout_no_wrap","interact","add_sized","add_enabled"]);
const workflowThemePaintMethods = new Set(["paint_bordered_surface","paint_button_hover","paint_button_hover_corners","paint_surface_outline","paint_soft_rule","action","action_with_min_width","action_full_width","review_action"]);
const workflowPaintAllowance = new Map([
  ["workflow_header:galley ( Pos2 :: new ( text_rect . left ( ) , text_rect . center ( ) . y - galley . size ( ) . y / 2.0 ) , galley , theme :: text_ink ( theme :: TextRole :: Value , theme :: TextState :: Normal ) )",1],
  ["workflow_signals:paint_bordered_surface ( ui . painter ( ) , block , theme :: WORKFLOW_SIGNAL_BLOCK_RADIUS , theme :: surface_palette ( theme :: SurfaceRole :: WorkflowSignalBlock , theme :: VisualState :: Normal ) . fill , theme :: surface_palette ( theme :: SurfaceRole :: WorkflowSignalBlock , theme :: VisualState :: Normal ) . border )",1],
  ["workflow_signals:paint_bordered_surface ( ui . painter ( ) , lamp , theme :: WORKFLOW_SIGNAL_RADIUS , fill , border )",1],
  ["group_frame:interact ( label . rect , Id :: new ( ( <literal> , ship . id . as_str ( ) , in_preview ) ) , egui :: Sense :: click ( ) )",1],
  ["pending_frame:interact ( response . rect , Id :: new ( ( <literal> , draft . id . as_str ( ) , 0 usize , in_preview ) ) , egui :: Sense :: click ( ) )",1],
  ["pending_frame:interact ( response . rect , Id :: new ( ( <literal> , draft . id . as_str ( ) , index , in_preview ) ) , egui :: Sense :: click ( ) )",1],
]);
const compactWorkflowScopes=new Set(["workflow_primary_at","workflow_header","workflow_signals","workflow_action_line","workflow_compact_rows"]);
const workflowContracts = {
  "workflow_primary_at:workflow_fixed_action":1,
  "workflow_header:workflow_menu":1,
  "workflow_action_line:workflow_primary_at":1,
  "workflow_action_line:workflow_signals":1,
  "workflow_action_line:workflow_fixed_action":1,
};

const controls = [
  "Button :: new (","Frame :: new (","TextEdit :: singleline (",
  "TextEdit :: multiline (","Checkbox :: new (","ComboBox ::",
  "Window :: new (",". button (",". checkbox (",
  ". text_edit_singleline (",". text_edit_multiline (",
  "ScrollStyle :: solid (","ScrollStyle :: floating ("
];
// Native controls that were previously absent from the shared gate.
// Every production use must go through its owning constructor; the same
// rule also applies inside components.rs rather than trusting the file.
// These primitives have moved out of the legacy compatibility facade.
// Do not grant the new modules a file-wide native-control exception.
const extractedControlOwners = new Map([
  ["Checkbox :: new (",new Set(["checkbox/mod.rs:checkbox"])],
  [". checkbox (",new Set()],
  ["ScrollStyle :: solid (",new Set(["scrollbar/mod.rs:management_scroll_style"])],
  ["ScrollStyle :: floating (",new Set()],
  ["Button :: new (",new Set([
    "button/mod.rs:action_with_palette","button/mod.rs:window_control",
    "button/mod.rs:management_date_segment",
    "button/mod.rs:date_navigation_segment_button_with_fill",
    "button/mod.rs:calendar_day","button/mod.rs:bordered_choice","dropdown/mod.rs:management_dropdown_trigger_inner"
  ])],
  ["Button :: selectable (",new Set(["dropdown/mod.rs:management_dropdown_option_inner"])],
  ["TextEdit :: singleline (",new Set(["input/mod.rs:singleline_editor"])],
  ["TextEdit :: multiline (",new Set(["input/mod.rs:multiline_editor"])],
]);
const ownedControls = new Map([
  ["CollapsingHeader :: new (","button/mod.rs:collapsing_header"],
  ["Slider :: new (","input/mod.rs:ocr_zoom_slider"],
  ["DragValue :: new (",null],["RadioButton :: new (","checkbox/mod.rs:management_table_radio"],
  ["SelectableLabel :: new (",null],["ProgressBar :: new (",null],
  ["Spinner :: new (",null],["Separator :: new (",null],
  ["ImageButton :: new (",null],[". radio (",null],[". radio_value (",null],
  [". small_button (",null],[". toggle_value (",null],
  [". selectable_label (",null],[". selectable_value (","dropdown/mod.rs:management_dropdown_option_inner"],
  [". spinner (",null],[". show_tooltip_ui (",null],[". show_tooltip_text (",null],
  [". on_hover_ui (",null],[". on_hover_ui_at_pointer (",null],
]);
const paletteConstructors = ["from_rgb","from_rgba_unmultiplied",
  "from_rgba_unmultiplied_const","from_rgba_premultiplied","from_gray",
  "from_rgb_additive","from_rgba_premultiplied_const"];
const retiredControlAliases = {
  "theme": [
    "docked_pane_frame",
    "modal_frame",
    "ModalNestedRole",
    "modal_nested_role_frame",
    "workflow_group_card_frame",
    "workflow_shipment_row_frame",
    "settings_help_surface_frame",
    "category_ancestor_frame",
    "section_frame",
    "management_master_table_frame",
    "freight_summary_frame",
    "review_issue_frame",
    "review_issue_card",
    "preview_surface_frame",
    "source_document_frame",
    "management_scroll_style",
    "management_table_scroll_style",
    "action",
    "action_full_width",
    "action_with_min_width",
    "action_style",
    "review_action",
    "paint_button_hover",
    "paint_button_hover_corners",
    "window_control",
    "WindowControl",
    "field_action_palette"
  ],
  "components": [
    "management_body_state_inline",
    "text_exceeds_rect",
    "overflow_tooltip_needed",
    "truncated_label",
    "label_for_explicit_tooltip",
    "truncated_label_for_explicit_tooltip",
    "overflow_tooltip",
    "shortened_text_tooltip",
    "overflow_region_tooltip",
    "positioned_text_overflow",
    "ManagementChevronDirection",
    "paint_chevron_at_angle",
    "paint_chevron_at_angle_scaled",
    "paint_management_chevron_with_color",
    "paint_management_chevron",
    "date_navigation_segmented_surface",
    "navigation_segment_child",
    "section_divider",
    "section_divider_with_top_gap",
    "soft_divider",
    "form_field_label_sized",
    "form_field_label",
    "display_won",
    "display_money_number",
    "paint_shipment_detail_surface",
    "checkbox",
    "checkbox_list_row",
    "management_table_checkbox",
    "management_table_checkbox_rect",
    "scroll_area",
    "ScrollAxes",
    "management_single_list_scroll_height",
    "management_single_list_scroll_height_geometry",
    "modal_ocr_review_rect",
    "modal_master_content_from_ui",
    "modal_master_overlay_ui",
    "modal_master_ocr_body_is_usable",
    "modal_window",
    "ModalEditorBodyGeometry",
    "ModalEditorGeometry",
    "ModalEditorWorkspace",
    "modal_flow_workspace",
    "modal_flow_workspace_measured",
    "modal_workspace_footer_reserve",
    "modal_editor_workspace",
    "fixed_form_editor_window",
    "ModalMasterLayout",
    "modal_master_layout",
    "ModalMasterWorkspace",
    "modal_master_pixel_aligned_rect",
    "modal_master_content_rect",
    "modal_master_rule_rect",
    "modal_master_action_area",
    "modal_master_workspace_background",
    "modal_master_workspace_finish",
    "modal_master_header_in_rect",
    "modal_master_header_with_toolbar_height",
    "modal_master_toolbar_rule_rect",
    "modal_master_header_toolbar_rect",
    "modal_master_header_with_toolbar_in_rect",
    "modal_master_footer_in_rect",
    "modal_action_row",
    "modal_editor_body_max_height",
    "modal_body_height_budget",
    "modal_list_max_height",
    "modal_plain_body_region",
    "modal_master_body",
    "modal_section_heading",
    "modal_master_body_section",
    "modal_section_measured",
    "modal_master_controlled_spacing",
    "nested_modal_window",
    "DecisionWorkspace",
    "decision_workspace",
    "decision_content",
    "decision_window",
    "show_decision_window",
    "modal_backdrop",
    "modal_window_layer",
    "modal_foreground_for_window",
    "modal_labeled_row",
    "modal_grid_row",
    "modal_labeled_row_with_width",
    "fixed_scroll_panel",
    "management_pending_primary_card",
    "management_summary_card",
    "management_summary_card_value",
    "measured_management_master_card",
    "measured_management_section_card",
    "align_management_primary_card",
    "management_primary_card_min_inner_height",
    "management_card_min_height_for_insets",
    "management_master_table_card_min_inner_height",
    "fill_management_primary_card",
    "FieldKind",
    "field",
    "compact_text_field",
    "flexible_text_field",
    "multiline_text_field",
    "multiline_text_field_sized",
    "money_field",
    "money_field_with_unit",
    "money_edit_text",
    "parse_money_input",
    "management_date_text_field",
    "management_search_field",
    "reception_source_text_edit",
    "reception_recipient_inline_cell_editor",
    "reception_inline_cell_editor",
    "reception_freight_inline_cell_editor",
    "reception_item_numeric_editor",
    "ReceptionNumericCell",
    "reception_numeric_edit_finished",
    "paint_required_input",
    "ManagementSearchChoice",
    "management_dropdown",
    "management_status_dropdown",
    "management_dropdown_compact",
    "management_dropdown_values",
    "management_searchable_dropdown",
    "management_dropdown_option",
    "management_dropdown_option_values",
    "management_status_dropdown_option",
    "management_dropdown_compact_option",
    "management_dropdown_trigger",
    "management_dropdown_trigger_full_label",
    "management_table_container_style",
    "management_table_cells",
    "management_table_row_fill",
    "management_table_row_body",
    "management_table_column_rules",
    "paint_management_table_row_background",
    "paint_management_table_row_rule",
    "management_readonly_table",
    "icon_action_button",
    "management_date_segment",
    "management_date_segment_corners",
    "ManagementDateSegmentEdge",
    "WorkflowFixedAction",
    "workflow_fixed_action",
    "paint_workflow_auxiliary_content"
  ]
};
const retired = [
  "components :: table_header (","components :: table_row (",
  "components :: record_card (","components :: summary_strip (",
  "modal_master_spaced_divider ("
];

// Exclude test modules/functions, not production code after a test module.
// Inline cfg(test) probes remain visible; they cannot hide subsequent code.
function productionTokens(source){
  const tokens=tokenizeRust(source);
  const v=tokens.map(t=>t.kind==="literal"?"<literal>":t.v.replace(/^r#/,""));
  const out=[];let testPairs;
  for(let i=0;i<tokens.length;i++){
    if(v.slice(i,i+7).join(" ")==="# [ cfg ( test ) ]"){
      let j=i+7;
      // Explicit test-only visibility and adjacent attributes are not
      // production exports. Keep inline test probes/let statements visible.
      while(v[j]==="#"&&v[j+1]==="["){
        let depth=1;j+=2;
        while(j<v.length&&depth){if(v[j]==="[")depth++;if(v[j]==="]")depth--;j++;}
      }
      if(v[j]==="pub"){
        j++;if(v[j]==="("){while(j<v.length&&v[j]!==")")j++;j++;}
      }
      while(["async","unsafe","extern"].includes(v[j])||
        (v[j]==="const"&&v[j+1]==="fn")){j++;if(v[j]==="<literal>")j++;}
      if(["mod","fn","const","use"].includes(v[j])){
        const kind=v[j];let k=j+1;
        if(["const","use"].includes(kind)){
          testPairs??=delimiterPairs(v);
          while(k<v.length&&v[k]!==";"){k=testPairs.has(k)?testPairs.get(k)+1:k+1;}
          if(v[k]===";"){i=k;continue;}
        }else{
          while(k<v.length&&v[k]!=="{"&&v[k]!==";")k++;
          if(v[k]==="{"){
            let depth=1;k++;
            while(k<v.length&&depth){if(v[k]==="{")depth++;if(v[k]==="}")depth--;k++;}
            if(depth)throw Error("Unclosed cfg(test) item");
            i=k-1;continue;
          }
        }
      }
    }
    out.push({...tokens[i],literal:tokens[i].kind==="literal"?tokens[i].v:undefined,v:v[i]});
  }
  return out;
}

// The same delimiter matching used in the existing glob/state layout audits.
// Keep pairs forward-only so range scans skip nested calls and literals.
function delimiterPairs(v){
  const pairs=new Map(),stack=[];
  for(let i=0;i<v.length;i++){
    if(["(","[","{"].includes(v[i]))stack.push(i);
    else if([")","]","}"].includes(v[i])){
      const open=stack.pop();
      if(open!==undefined&&{"(":")","[":"]","{":"}"}[v[open]]===v[i])pairs.set(open,i);
    }
  }
  return pairs;
}
function afterAngles(v,pairs,start){
  if(v[start]!=="<")return -1;
  let depth=1;
  for(let i=start+1;i<v.length;i++){
    if(pairs.has(i)){i=pairs.get(i);continue;}
    if(v[i]==="<")depth++;
    if(v[i]===">"&&v[i-1]!=="-"&&--depth===0)return i+1;
    if(v[i]===";")break;
  }
  return -1;
}
// name ( ... ) and name :: <T> ( ... ) have the same call ownership.
function callOpen(v,pairs,next){
  if(v[next]==="::"&&v[next+1]==="<")next=afterAngles(v,pairs,next+1);
  return v[next]==="("&&pairs.has(next)?next:-1;
}
function functionScopes(v,pairs){
  const bodies=new Map();
  for(let i=0;i<v.length;i++){
    if(v[i]!=="fn"||!/^(?:r#)?[A-Za-z_]\w*$/.test(v[i+1]??""))continue;
    let j=i+2;
    if(v[j]==="<")j=afterAngles(v,pairs,j);
    if(j<0||v[j]!=="("||!pairs.has(j))continue;
    j=pairs.get(j)+1;
    // Skip nested types and const generic arguments in the signature.
    for(;j<v.length&&v[j]!==";";j++){
      if(v[j]==="<"){const end=afterAngles(v,pairs,j);if(end<0)break;j=end-1;continue;}
      if(v[j]==="{"&&pairs.has(j)){bodies.set(j,{name:v[i+1],end:pairs.get(j)});break;}
      if(pairs.has(j))j=pairs.get(j);
    }
  }
  const scopes=[],active=[];
  for(let i=0;i<v.length;i++){
    while(active.length&&i>active.at(-1).end)active.pop();
    if(bodies.has(i))active.push(bodies.get(i));
    scopes.push(active.at(-1)?.name??"");
  }
  return scopes;
}
// Only the fixed positional prefix is inspected; do not split closure
// parameter commas or interpret arbitrary Rust expressions as geometry.
function callPrefix(v,pairs,open,count){
  const args=[];let start=open+1;
  for(let i=start;i<=pairs.get(open)&&args.length<count;i++){
    if(pairs.has(i)){i=pairs.get(i);continue;}
    if(v[i]==="::"&&v[i+1]==="<"){
      const end=afterAngles(v,pairs,i+1);if(end>0){i=end-1;continue;}
    }
    if(v[i]===","||i===pairs.get(open)){
      args.push(v.slice(start,i).join(" "));start=i+1;
    }
  }
  return {args,next:start};
}

// Context methods use a non-reentrant lock. A callback may operate on its
// supplied guard, but must not enter Context/Response again before returning.
// This is a lexical guard for direct reentry, not a whole-program lock proof.
export function auditContextLocks(source,file){
  const tokens=productionTokens(source),v=tokens.map(t=>t.v),hits=[];
  const guards=new Set(["data","data_mut","memory","memory_mut","input","input_mut","fonts","fonts_mut"]);
  const reentry=new Set([...guards,"request_repaint","request_repaint_after",
    "request_focus","surrender_focus","content_rect","viewport_rect",
    "cumulative_frame_nr","cumulative_pass_nr","set_cursor_icon","layer_id_at"]);
  const responseCalls=new Set(["has_focus","gained_focus","lost_focus","request_focus","surrender_focus","scroll_to_me"]);
  for(let i=0;i<v.length-2;i++){
    const direct=v[i]==="."&&guards.has(v[i+1])&&v[i+2]==="(";
    const wrapper=(file==="overlay.rs"&&v[i]==="with_scope"||
      file==="floating_notice.rs"&&v[i]==="with_state")&&v[i+1]==="("&&v[i-1]!=="fn";
    if(!direct&&!wrapper)continue;
    const open=i+(direct?2:1);
    let depth=1,end=open+1;
    for(;end<v.length&&depth;end++){
      if(v[end]==="(")depth++;
      else if(v[end]===")")depth--;
    }
    // Only lock-taking closures, not arbitrary methods named data/input.
    const start=v.indexOf("|",open+1);
    if(start<0||start>=end)continue;
    const close=v.indexOf("|",start+1);
    if(close<0||close>=end)continue;
    for(let j=close+1;j<end-2;j++){
      const method=v[j+1],receiver=v[j-1];
      const guardArg=v[start+1]==="mut"?v[start+2]:v[start+1];
      const directGuardFocus=direct&&["memory","memory_mut"].includes(v[i+1])&&
        receiver===guardArg&&["request_focus","surrender_focus"].includes(method);
      const nested=v[j]==="."&&v[j+2]==="("&&!directGuardFocus&&(
        reentry.has(method)||
        method==="ctx"||
        (responseCalls.has(method)&&/^(response|owner|trigger|r)$/.test(receiver??""))
      );
      const staticResponse=v[j]==="Response"&&v[j+1]==="::"&&responseCalls.has(v[j+2]);
      const staticPopup=v[j]==="Popup"&&v[j+1]==="::";
      const nestedWrapper=wrapper&&v[j]===v[i]&&v[j+1]==="(";
      if(nested||staticResponse||staticPopup||nestedWrapper){
        hits.push({line:tokens[j].line,rule:"egui context reentry inside locked callback"});
      }
    }
  }
  return hits;
}
function contextLockSelfTest(){
  assert.equal(auditContextLocks("ctx.data_mut(|data|{data.insert_temp(id,response.has_focus());});","view_state.rs").length,1);
  assert.equal(auditContextLocks("let focused=response.has_focus();ctx.data_mut(|data|data.insert_temp(id,focused));","view_state.rs").length,0);
  assert.equal(auditContextLocks("ctx.memory(|memory|memory.has_focus(id));","cell_navigation.rs").length,0);
  assert.equal(auditContextLocks("ctx.memory_mut(|m|m.surrender_focus(id));","manual_workspace.rs").length,0);
  assert.equal(auditContextLocks("ctx.input(|input|ctx.memory(|m|m.focused()));","screen.rs").length,1);
  assert.equal(auditContextLocks("with_state(ctx,|state|{ctx.request_repaint();});","floating_notice.rs").length,1);
}

// Direct UI height writes are reserved for the card policy owner and reviewed
// non-card geometry (split panes, toolbar slots, document/table viewports).
// Match file, enclosing function, receiver, complete arguments and count.
// Neither a whole screen nor a whole component module is exempt.
const heightWriteAllowances=new Map([
  ["ui_layout/geometry.rs:set_fixed_height:ui.set_height(aligned_extent(height))",1],
  ["ui_layout/geometry.rs:reserve_min_height:ui.set_min_height(aligned_extent(height))",1],
]);
export function auditCardHeights(source,file,review=null){
  const tokens=productionTokens(source),v=tokens.map(t=>t.v),hits=[],used=new Map();
  const setters=new Set(["set_min_height","set_height","set_max_height"]);
  let fn="";
  for(let i=0;i<v.length;i++){
    if(v[i]==="fn"&&/^[A-Za-z_]\w*$/.test(v[i+1]??""))fn=v[i+1];
    const name=v[i]?.replace(/^r#/,"");
    if(!setters.has(name)||![".","::"].includes(v[i-1]))continue;
    if(review!==null&&file==="ui_layout/geometry.rs"&&["set_fixed_height","reserve_min_height"].includes(fn))continue;
    // Also reject method references/UFCS forms; none is a reviewed exception.
    let end=i;
    if(v[i+1]==="("){
      let depth=0;
      for(let j=i+1;j<v.length;j++){
        if(v[j]==="(")depth++;
        else if(v[j]===")"&&--depth===0){end=j;break;}
      }
    }
    const call=v.slice(Math.max(0,i-2),end+1).join("");
    const key=file+":"+fn+":"+call;
    const count=(used.get(key)||0)+1;
    used.set(key,count);
    if(count>(heightWriteAllowances.get(key)||0)){
      hits.push({line:tokens[i].line,rule:"raw UI height write: "+call+
        "; use card::apply_height_policy / shared card or viewport geometry"});
    }
  }
  return hits;
}
function cardHeightSelfTest(){
  const check=(source,file="new_screen.rs")=>auditCardHeights(source,file).length;
  assert.equal(check("fn render(){card.set_min_height(320.0);}"),1);
  assert.equal(check("fn render(){ui.set_height(h);ui.set_max_height(h);}"),2);
  assert.equal(check("fn render(){egui::Ui::set_min_height(ui,h);}"),1);
  assert.equal(check("fn render(){let setter=Ui::set_min_height;}"),1);
  assert.equal(check("fn render(){ui.r#set_min_height(h);}"),1);
  assert.equal(check("fn render(){crate::card::apply_height_policy(ui,CardHeightPolicy::FitContent,h);}"),0);
  assert.equal(check("fn render(){scroll_area(axes).max_height(h);ui.allocate_exact_size(size,sense);}"),0);
  assert.equal(check('fn render(){/* ui.set_height(h); */ let s="ui.set_min_height(h)";}'),0);
  assert.equal(check("#[cfg(test)] mod tests{fn test(){ui.set_height(h);}} fn render(){}"),0);
  const allowed="fn reserve_min_height(){ui.set_min_height(aligned_extent(height));}";
  const owner="ui_layout/geometry.rs";
  assert.equal(check(allowed,owner),0);
  assert.equal(check(allowed.replace("aligned_extent(height)","height"),owner),1);
  assert.equal(check(allowed.replace("ui.set_min_height(aligned_extent(height));","ui.set_min_height(aligned_extent(height));ui.set_min_height(aligned_extent(height));"),owner),1);
  assert.equal(check(allowed,"new_screen.rs"),1);
  assert.equal(check("fn other(){ui.set_min_height(height);}",owner),1);
  const viewport="fn details_and_freight(){pane.set_height(review_rect.height());}";
  assert.equal(check(viewport,"main.rs"),1);
  assert.equal(check("fn details_and_freight(){pane.set_height(review_rect.height());pane.set_height(review_rect.height());}","main.rs"),2);
  assert.equal(check("fn virtual_fixed_rows(){body.set_min_height(row_height*total_rows as f32);}","table/mod.rs"),1);
  console.log("EGUI_CARD_HEIGHT_SELFTEST_PASS",19);
}

// Indirect vertical expansion must use shared geometry or an existing
// reviewed layout reservation. Ordinary spacing tokens remain available.
// Scope each exception to the exact call and occurrence count.
const indirectHeightAllowances=new Map([
  ["main.rs:show_ocr_review:line.add_space(left_pad)",1],
  ["main.rs:top_bar:bar.allocate_space(Vec2::new(icon_and_gap+wordmark.size().x,theme::HEADER_HEIGHT,))",1],
  ["main.rs:kakao_pane:pane.set_min_size(slot.size())",1],
  ["main.rs:kakao_pane:toolbar.add_space(theme::KAKAO_TOOLBAR_PAD_X)",1],
  ["main.rs:kakao_pane:right.add_space(theme::KAKAO_TOOLBAR_PAD_X)",1],
  ["main.rs:kakao_pane:center.add_space(((slot.height()-theme::ACTION_EMPHASIZED_HEIGHT)/2.0).max(0.0))",1],
  ["main.rs:reception:ui.allocate_space(Vec2::new(content_width,content_height))",1],
  ["main.rs:source_and_message:ui.allocate_space(Vec2::new(width,height))",1],
  ["main.rs:source_section:progress.add_space(((body_rect.height()-content_height)/2.0).max(0.0))",1],
  ["main.rs:source_section:intake.add_space(balanced_gap)",2],
  ["main.rs:details_and_freight:ui.allocate_space(Vec2::new(full_width,full_height))",1],
  ["main.rs:other_page:host.allocate_space(Vec2::new(content_width,height))",1],
  ["item_editor.rs:detail_information:ui.add_space((height-used-theme::ACTION_STANDARD_HEIGHT-theme::SPACE_8).max(theme::SPACE_8))",1],
  ["item_editor.rs:show:line.add_space(ITEM_DETAIL_PANEL_GAP)",1],
  ["manual_workspace.rs:show:sheet.add_space(crate::ui_layout::RECEPTION_STACKED_CARD_GAP)",1],
  ["card/mod.rs:apply_height_policy:ui.expand_to_include_y(target.bottom())",1],
  ["ui_layout/geometry.rs:reserve_min_size:ui.set_min_size(aligned_allocation_size(size))",1],
  ["ui_layout/geometry.rs:shared_allocate_space:self.allocate_space(aligned_allocation_size(size))",1],
  ["card/mod.rs:parallel_frames:ui.advance_cursor_after_rect(bounds)",1],
  ["card/mod.rs:management_summary_card_with_role_and_state:cell.add_space(theme::FREIGHT_SUMMARY_TEXT_GAP)",1],
  ["card/mod.rs:align_management_primary_card:ui.add_space(remaining)",1],
  ["popup/mod.rs:before_body:ui.add_space((target-top).max(0.0))",1],
  ["popup/mod.rs:navigation_tabs:ui.add_space(MODAL_NAVIGATION_TAB_BODY_GAP)",1],
  ["popup/mod.rs:before_footer:ui.add_space((target-top).max(0.0))",1],
  ["popup/mod.rs:editor_body_with_policy:ui.add_space((target_top-cursor_top).max(0.0))",1],
  ["popup/mod.rs:body:ui.add_space((target-top).max(0.0))",1],
  ["popup/mod.rs:framed_body:ui.add_space((target-top).max(0.0))",1],
  ["popup/mod.rs:before_actions:ui.add_space((target-top).max(0.0))",1],
  ["ui_layout.rs:management_page_title_top_gap:ui.add_space((theme::MANAGEMENT_TITLE_TOP_INSET-theme::PANEL_GAP).max(0.0))",1],
  ["ui_layout.rs:reception_items_to_freight_gap:ui.add_space(theme::RECEPTION_ITEMS_TO_FREIGHT_GAP)",1],
  // The shared transition reserves room before painting an intact control.
  ["ui_effects.rs:conditional_panel_row:ui.add_space(reserved_height*space)",1],
  ["navigation.rs:date_calendar:grid.allocate_space(egui::vec2(width,width))",1],
  ["order_history_detail.rs:show:ui.add_space(PANE_GAP)",1],
  ["composite_workflow.rs:workflow_details:ui.add_space(theme::WORKFLOW_CARD_PADDING_Y)",2],
  ["composite_workflow.rs:workflow_details:row.add_space(theme::WORKFLOW_CARD_PADDING_X)",1],
  ["workflow_board_ui.rs:reserve_compact_card:ui.add_space(theme::WORKFLOW_CARD_GAP)",1],
  ["workflow_board_ui.rs:show:ui.add_space(theme::WORKFLOW_CARD_GAP)",2],
]);
export function auditIndirectCardHeights(source,file){
  const tokens=productionTokens(source),v=tokens.map(t=>t.v),hits=[],used=new Map();
  const raw=new Set(["set_min_size","set_max_size","set_size","set_min_rect",
    "expand_to_include_rect","expand_to_include_y","expand_to_include_x","advance_cursor_after_rect",
    "set_cursor_pos","allocate_space","outer_margin"]);
  const spacers=/^(?:(?:crate::)?(?:theme|ui_tokens)::)?SPACE_(?:2|4|6|8|12|16|24)$|^theme::(?:MANAGEMENT_TITLE_TAB_GAP|MANAGEMENT_HEADER_CONTENT_GAP|MANAGEMENT_AUXILIARY_BODY_GAP|SETTINGS_CARD_STACK_GAP|SETTINGS_FOOTER_GAP)$/;
  const numeric=x=>/^\d+(?:\.\d+)?$/.test(x??"");
  let fn="";
  for(let i=0;i<v.length;i++){
    if(v[i]==="fn"&&/^[A-Za-z_]\w*$/.test(v[i+1]??""))fn=v[i+1];
    const name=v[i]?.replace(/^r#/,"");
    if(![".","::"].includes(v[i-1]))continue;
    // Field reads (e.g. ScrollRailGeometry.outer_margin) reserve no UI size.
    if(v[i+1]!=="(")continue;
    if(!raw.has(name)&&!["add_space","allocate_exact_size","allocate_ui","allocate_ui_with_layout","inner_margin"].includes(name))continue;
    let end=i;
    if(v[i+1]==="("){
      let depth=0;
      for(let j=i+1;j<v.length;j++){
        if(v[j]==="(")depth++;
        else if(v[j]===")"&&--depth===0){end=j;break;}
      }
    }
    const args=v.slice(i+2,end), arg=args.join("");
    let suspicious=raw.has(name);
    if(name==="add_space")suspicious=v[i-1]!=="."||!spacers.test(arg);
    // Catch empty fixed-size children, not functional allocations with
    // real widgets or images. A discarded explicit hover-only rectangle
    // with a large literal height is also a blank reservation.
    if(["allocate_ui","allocate_ui_with_layout"].includes(name))
      suspicious=/,\|(?:_|[A-Za-z_]\w*)\|\{\}$/.test(arg);
    if(name==="allocate_exact_size"){
      const discarded=v[end+1]===";"&&
        ([";","{","}"].includes(v[i-3])||
         v.slice(i-5,i-2).join(" ")==="let _ =");
      const size=arg.match(/^(?:egui::)?(?:vec2|Vec2::new)\([^,]+,(\d+(?:\.\d+)?)\),/);
      const square=arg.match(/^Vec2::splat\((\d+(?:\.\d+)?)\),/);
      const width=arg.match(/^(?:egui::)?(?:vec2|Vec2::new)\((\d+(?:\.\d+)?),[^,]+\),/);
      suspicious=discarded&&/Sense::hover\(\)$/.test(arg)&&
        Math.max(Number(size?.[1]??square?.[1]??0),Number(width?.[1]??0))>24;
    }
    // Oversized margin literals on either axis bypass normal card insets.
    // Semantic frame margins remain controlled by the shared owner.
    if(name==="inner_margin"){
      const scalar=numeric(arg)&&Number(arg)>24;
      const sym=arg.match(/^(?:egui::)?Margin::symmetric\([^,]+,(\d+(?:\.\d+)?)(?:asi8)?\)$/);
      const horizontal=arg.match(/^(?:egui::)?Margin::symmetric\((\d+(?:\.\d+)?)(?:asi8)?,[^,]+\)$/);
      const edges=[...arg.matchAll(/(?:top|bottom|left|right):(\d+(?:\.\d+)?)(?:,|\})/g)];
      suspicious=scalar||Number(sym?.[1]??0)>24||Number(horizontal?.[1]??0)>24||edges.some(m=>Number(m[1])>24);
    }
    if(!suspicious)continue;
    const call=v.slice(Math.max(0,i-2),end+1).join("");
    const key=file+":"+fn+":"+call;
    const count=(used.get(key)||0)+1;used.set(key,count);
    if(count>(indirectHeightAllowances.get(key)||0))
      hits.push({line:tokens[i].line,rule:"unreviewed indirect UI size reservation: "+call+
        "; use shared card/viewport geometry or semantic spacing"});
  }
  return hits;
}
function indirectCardHeightSelfTest(){
  const check=(s,file="new_screen.rs")=>auditIndirectCardHeights(s,file).length;
  const cases=[
    ["fn render(){ui.add_space(320.0);}",1],
    ["fn render(){ui.add_space(height-used);}",1],
    ["fn render(){ui.add_space(theme::SPACE_12);}",0],
    ["fn render(){ui.add_space(crate::ui_tokens::SPACE_8);}",0],
    ["fn render(){ui.set_min_size(Vec2::new(w,h));}",1],
    ["fn render(){ui.set_max_size(size);}",1],
    ["fn render(){ui.expand_to_include_rect(rect);}",1],
    ["fn render(){ui.advance_cursor_after_rect(rect);}",1],
    ["fn render(){ui.allocate_space(Vec2::new(w,h));}",1],
    ["fn render(){ui.allocate_ui_with_layout(size,layout,|_|{});}",1],
    ["fn render(){ui.allocate_ui(size,|child|{draw(child);});}",0],
    ["fn render(){ui.allocate_exact_size(Vec2::new(w,300.0),Sense::hover());}",1],
    ["fn render(){let _=ui.allocate_exact_size(Vec2::splat(300.0),Sense::hover());}",1],
    ["fn render(){let (rect,_)=ui.allocate_exact_size(Vec2::new(w,300.0),Sense::hover());paint(rect);}",0],
    ["fn render(){frame.inner_margin(100.0);}",1],
    ["fn render(){frame.inner_margin(egui::Margin::symmetric(8,100));}",1],
    ["fn render(){frame.inner_margin(egui::Margin{top:100,bottom:8,left:8,right:8});}",1],
    ["fn render(){frame.inner_margin(egui::Margin::symmetric(100,8));}",1],
    ["fn render(){frame.inner_margin(egui::Margin{left:100,right:8,top:8,bottom:8});}",1],
    ["fn render(){frame.inner_margin(egui::Margin::symmetric(12,8));}",0],
    ["fn render(){ui.expand_to_include_x(x);}",1],
    ["fn render(){ui.allocate_exact_size(Vec2::new(300.0,h),Sense::hover());}",1],
    ["fn render(){let (r,_)=ui.allocate_exact_size(Vec2::new(300.0,h),Sense::hover());paint(r);}",0],
    ["fn render(){frame.outer_margin(margin);}",1],
    ["fn render(){scroll_area(axes).max_height(h);}",0],
    ["fn render(){/* ui.add_space(300.0); */ let s=\"ui.set_min_size(size)\";}",0],
    ["#[cfg(test)] mod tests{fn t(){ui.allocate_space(size);}} fn render(){}",0],
  ];
  for(const [source,expected] of cases)assert.equal(check(source),expected,source);
  const existing="fn source_section(){intake.add_space(balanced_gap);}";
  assert.equal(check(existing,"main.rs"),0);
  assert.equal(check(existing,"new_screen.rs"),1);
  assert.equal(check(existing.replace("balanced_gap","height"),"main.rs"),1);
  assert.equal(check("fn source_section(){"+ "intake.add_space(balanced_gap);".repeat(3)+"}","main.rs"),1);
  console.log("EGUI_INDIRECT_CARD_HEIGHT_SELFTEST_PASS",cases.length+4);
}

// Reviewed width writes: card policy owner and existing non-card geometry.
// Exact file/function/receiver/argument/count, not whole-screen exemptions.
const widthWriteAllowances=new Map([
  ["ui_layout/geometry.rs:apply_width_policy:ui.set_min_width(width)",1],
  ["ui_layout/geometry.rs:apply_width_policy:ui.set_width(width)",1],
  ["ui_layout/geometry.rs:apply_width_policy:ui.set_max_width(width)",1],
]);
export function auditCardWidths(source,file,review=null){
  const tokens=productionTokens(source),v=tokens.map(t=>t.v),hits=[],used=new Map();
  const setters=new Set(["set_min_width","set_width","set_max_width"]);
  let fn="";
  for(let i=0;i<v.length;i++){
    if(v[i]==="fn"&&/^[A-Za-z_]\w*$/.test(v[i+1]??""))fn=v[i+1];
    const name=v[i]?.replace(/^r#/,"");
    if(!setters.has(name)||![".","::"].includes(v[i-1]))continue;
    if(review!==null&&file==="ui_layout/geometry.rs"&&fn==="apply_shared_width")continue;
    // Also reject method references/UFCS forms; none is a reviewed exception.
    let end=i;
    if(v[i+1]==="("){
      let depth=0;
      for(let j=i+1;j<v.length;j++){
        if(v[j]==="(")depth++;
        else if(v[j]===")"&&--depth===0){end=j;break;}
      }
    }
    const call=v.slice(Math.max(0,i-2),end+1).join("");
    const key=file+":"+fn+":"+call;
    const count=(used.get(key)||0)+1;
    used.set(key,count);
    if(count>(widthWriteAllowances.get(key)||0)){
      hits.push({line:tokens[i].line,rule:"raw UI width write: "+call+
        "; use ui_layout::geometry::apply_width_policy / shared card or viewport geometry"});
    }
  }
  return hits;
}
function cardWidthSelfTest(){
  const check=(s,file="new_screen.rs")=>auditCardWidths(s,file).length;
  const cases=[
    ["fn show(){card.set_width(320.0);}",1],
    ["fn show(){card.set_min_width(w);card.set_max_width(w);}",2],
    ["fn show(){egui::Ui::set_width(ui,w);}",1],
    ["fn show(){let write=Ui::set_width;}",1],
    ["fn show(){ui.r#set_width(w);}",1],
    ["fn show(){crate::ui_layout::geometry::apply_width_policy(ui,CardWidthPolicy::FillAvailable,w);}",0],
    ["fn show(){scroll_area(axes).max_width(w);}",0],
    ['fn show(){/* ui.set_width(w); */ let s="ui.set_width(w)";}',0],
    ["#[cfg(test)] mod tests{fn t(){ui.set_width(w);}} fn show(){}",0],
  ];
  for(const [source,expected] of cases)assert.equal(check(source),expected,source);
  const owner="fn apply_width_policy(){ui.set_min_width(width);ui.set_width(width);ui.set_max_width(width);}";
  assert.equal(check(owner,"ui_layout/geometry.rs"),0);
  assert.equal(check(owner,"new_screen.rs"),3);
  assert.equal(check(owner.replace("ui.set_min_width(width)","ui.set_min_width(width+1.0)"),"ui_layout/geometry.rs"),1);
  assert.equal(check("fn other(){ui.set_width(width);}","card/mod.rs"),1);
  const viewport="fn details_and_freight(){pane.set_width(review_rect.width());}";
  assert.equal(check(viewport,"main.rs"),1);
  assert.equal(check(viewport.replace("pane.","card."),"main.rs"),1);
  assert.equal(check("fn details_and_freight(){"+"pane.set_width(review_rect.width());".repeat(4)+"}","main.rs"),4);
  console.log("EGUI_CARD_WIDTH_SELFTEST_PASS",cases.length+7);
}

// CT-04-A: a single lexical owner for the full and standalone audit.
function auditDividerContracts(tokens,file){
  const v=tokens.map(t=>t.v);
  const hits=[],used=new Map();
  const flag=(i,rule)=>hits.push({line:tokens[i].line,rule});
  const pairs=v.some(x=>["soft_divider","soft_rule","divider","separator"].includes(x))?delimiterPairs(v):null;
  const scopes=pairs?functionScopes(v,pairs):null;
  if(!pairs)return hits;
  for(let i=0;i<v.length;i++){
    if(v[i]==="soft_divider"&&!(file==="ui_primitives.rs"&&v[i-1]==="fn")){
      if(v[i-2]==="ui_primitives"&&v[i-1]==="::"&&v[i+1]==="("&&pairs.has(i+1)){
        const args=callPrefix(v,pairs,i+1,2).args;
        const key=file+":"+scopes[i]+":"+args[0];
        const count=(used.get(key)||0)+1;used.set(key,count);
        if(args.length!==1||count>(compact.get(key)||0))flag(i,"unreviewed compact divider: "+key);
      }else flag(i,"compact divider requires direct ui_primitives::soft_divider call");
    }
    // Preserve the original top-level Rust raw-divider boundary as well
    // as the recursive Node screen scan. Actual theme implementation is
    // exempt; shared table paint_soft_rule is a separate owner contract.
    if(file==="theme.rs")continue;
    if(v[i]==="soft_rule"||v[i]==="divider"){
      if(v[i-2]!=="theme"||v[i-1]!=="::"||v[i+1]!=="(")continue;
      const args=pairs.has(i+1)?callPrefix(v,pairs,i+1,2).args:[];
      if(file==="ui_primitives.rs"&&scopes[i]==="soft_divider"&&
         v[i]==="soft_rule"&&args.length===1&&args[0]==="ui"&&
         v[pairs.get(i+1)+1]===";")continue;
      flag(i,"raw divider bypass: theme :: "+v[i]+" (");
    }
    if(v[i]==="separator"&&v[i-1]==="."&&v[i+1]==="(")
      flag(i,"raw divider bypass: . separator (");
  }
  return hits;
}

// Direct authored UI prose requires explicit approval. Existing text is a
// grandfathered comparison baseline, not a claim of user approval.
// Pin the last pre-policy source; never slide the baseline to HEAD/HEAD^.
const uiCopyBaseline="03473e1a3f8274968b7fd6db0728374991aea323";
const rejectedUiCopy=[
  "종사업장번호는 해당하는 경우에만 입력하세요.",
  "사업자번호만 입력하면 상태를 조회합니다. 상호명, 대표자, 개업일자까지 입력하면 등록정보를 확인합니다."
];
const approvedUiCopy=new Map([
  ['freight_manager.rs:show_basis_chooser:body:"택배비가 오르거나 내려 지금 쓰는 운임표가 택배사 요금과 달라졌을 때 사용합니다."',1],
  ['freight_manager.rs:show_basis_chooser:body_with_state:"새 기준을 적용하면 기존 기록은 보관 처리하고, 더 이상 추천에 사용하지 않습니다."',1],
  ['ui_layout.rs:interview_multiselect_footer:caption:"선택을 완료했습니다."',1],
  ['settings_view.rs:show_channel_free_parcel_minimum:body:"이상이면 고객에게 택배비를 청구하지 않습니다."',1],
  ["freight_manager.rs:show_basis_management:body:\"전체 운임 기준을 변경하면 기존 운임의 자동 추천을 중단합니다. \\\n                 변경 후 그룹별, 상품별 운임을 다시 확인하여 등록해야 합니다.\"",1],
  // Existing copy, with only the forbidden punctuation removed.
  ['category_manager.rs:show_folder_confirmation:body:"하위 분류 {}개 / 연결 상품 {}개"',1],
  ['category_manager.rs:show_overlays:caption:"직접 연결 상품 {}개 / 하위 분류 {}개"',1],
  // 298차 사용자 요청: only this empty input's hint, not a permanent label.
  ['settings_view.rs:show_business_modal:flexible_text_field:"해당 시 입력"',1],
  // 317차 transferred the already approved empty-field hint to its shared owner.
  ['settings_layout.rs:form_text_controls:flexible_text_field_with_required:"해당 시 입력"',1],
  // 342차: same baseline report caption and role; only the approved freight term changed.
  ['daily_settlement_manager.rs:show_page:caption:"미수, 입금 배분 누계, 발생 운임은 현재 조회 시점 기준"',1],
  ['settings_view.rs:show_channel_delete_confirmation:body:"‘{}’ 판매 경로를 삭제할까요?"',1],
  // SC-04 existing delete decision only, not permanent screen instructions.
  ["freight_manager.rs:show_amount_delete_confirmation:body:\"'{}' 정책을 삭제할까요?\"",1],
  ["freight_manager.rs:show_amount_delete_confirmation:body:\"사용 중인 정책 또는 이력이 있는 정책은 삭제할 수 없습니다.\"",1]
]);
function directUiCopy(source,file){
  const tokens=productionTokens(source),v=tokens.map(t=>t.v),pairs=delimiterPairs(v);
  const hits=[];let fn="";
  const textSinks=new Set(["label","colored_label","small","weak","caption","caption_with_state",
    "body","body_with_state","hint_text","flexible_text_field","flexible_text_field_with_required"]);
  // This intentionally targets directly authored sentences, not arbitrary
  // business values, labels, headings, or dynamic status expressions.
  const prose=raw=>/[가-힣]/.test(raw)&&(
    /(?:하세요|하십시오|합니다|됩니다|입니다|있습니다|없습니다|주세요|수 있다|해야 한다|해야 합니다|하는 경우|할 경우|하면|해 주세요|하시기 바랍니다|해당 시 입력)/.test(raw)
    || /[.!?。！？](?:"|#|\\n|$)/.test(raw)
    || (raw.match(/[가-힣]+/g)||[]).length>=6
  ) || /[A-Za-z]{2,}(?:\s+[A-Za-z]{2,}){5,}[.!?]/.test(raw);
  for(let i=0;i<v.length;i++){
    if(v[i]==="fn"&&/^[A-Za-z_]\w*$/.test(v[i+1]??""))fn=v[i+1];
    if(!textSinks.has(v[i])||v[i+1]!=="("||!pairs.has(i+1)||![".","::"].includes(v[i-1]))continue;
    const end=pairs.get(i+1);
    for(let k=i+2;k<end;k++){
      // Skip nested calls here; they have their own sink detection. Keep
      // direct literal branches and format!/concat! arguments visible.
      if(v[k]==="("&&pairs.has(k)&&v[k-1]!=="!"){
        k=pairs.get(k);continue;
      }
      const raw=tokens[k].literal;
      if(!raw||!/^(?:r#*|b)?"/.test(raw))continue;
      if(!prose(raw)&&!rejectedUiCopy.some(copy=>raw.includes(copy)))continue;
      hits.push({line:tokens[k].line,key:file+":"+fn+":"+v[i]+":"+raw,raw});
    }
  }
  return hits;
}
function auditUiCopy(source,file,previous=""){
  const hits=directUiCopy(source,file);
  if(source===previous)return hits.filter(hit=>rejectedUiCopy.some(copy=>hit.raw.includes(copy)))
    .map(hit=>({line:hit.line,rule:"rejected permanent UI guidance: "+hit.raw}));
  const allowed=new Map(approvedUiCopy);
  for(const hit of directUiCopy(previous,file))allowed.set(hit.key,(allowed.get(hit.key)||0)+1);
  const violations=[];
  for(const hit of hits){
    if(rejectedUiCopy.some(copy=>hit.raw.includes(copy))){
      violations.push({line:hit.line,rule:"rejected permanent UI guidance: "+hit.raw});continue;
    }
    const count=allowed.get(hit.key)||0;
    if(count)allowed.set(hit.key,count-1);
    else violations.push({line:hit.line,rule:"unapproved direct UI prose (review exact role/call/text): "+hit.key});
  }
  return violations;
}

// Scoped supplement for on-screen instructions supplied to shared reception UI.
// Do not classify popup details, validation errors or toast payloads as standing
// guidance. Keep the original fixed comparison baseline for direct text sinks.
const removedStandingUiCopy=[
  "예시용 가격표와 운임표 금액을 바꿔볼 수 있어요.",
  "송하인 이름, 주소 및 연락처를 입력하세요.",
  "정책명과 올바른 금액을 입력하세요.",
  "기본 송하인으로 사용할 출고지",
  "거래처와 발주 원문을 입력하면 수취인별 배송 건이 생성됩니다.",
  "상품과 주문 정보를 직접 입력합니다.",
  "인식된 텍스트는 직접 수정할 수 있습니다.",
  "상품을 검색해서 선택하면 전용 안내문을 등록할 수 있습니다.",
  "설정의 판매 경로에서 접수에 사용할 판매경로를 등록하고 표시하세요.",
  "첨부 이미지 {}건 / 이미지 미리보기는 아직 연결되지 않았습니다.",
  "발주서에 명시된 송하인이 없으면 등록 송하인을 사용합니다.",
];
const standingGuidanceSinks=new Map([
  ["intake_description",1],
  ["intake_description_slot",1],
]);
// Exact unmodified reception status/usage text carried by this focused check.
// This is compatibility, not retroactive user approval; do not auto-update.
const carriedStandingUiCopy=new Map([
  ['main.rs:source_section:intake_description_slot:"복사한 텍스트와 이미지를 자동으로 구분해 인식합니다."',1],
  ['main.rs:source_section:intake_description_slot:"판매 경로를 고른 뒤 목록에서 인식할 파일을 선택하세요."',1],
  ['main.rs:source_section:intake_description:"설정의 파일 관리에서 발주 이미지 수신 폴더를 지정하세요."',1],
  ['main.rs:source_section:intake_description:"저장된 수신 폴더 설정을 확인하고 있습니다."',1],
  ['main.rs:source_section:intake_description:"읽을 수 있는 새 파일이 없습니다. 파일을 넣은 뒤 판매 경로를 다시 누르세요."',1],
  ['main.rs:source_section:intake_description:"{label}: {}개 / 인식할 파일 선택"',1],
  ['main.rs:source_section:intake_description:"{label}: 수신 폴더 확인 중…"',1],
  ['main.rs:source_section:intake_description:"판매 경로 설정이 변경되었습니다. 판매 경로를 다시 선택하세요."',1],
]);
const approvedStandingUiCopy=new Map([
  // Approved inline empty state; shown only when no reception method has any route.
  ['main.rs:source_section:intake_description:"접수에 사용할 판매 경로가 없습니다."',1],

  // Exact wording approved in the capture UI proposal.
  ['main.rs:source_section:intake_description_slot:"판매경로를 선택한 후 화면에서 발주서 영역을 지정하세요."',1],
  // 2026-12-17: user explicitly retained this format description.
  ['main.rs:source_section:intake_description:"판매 경로를 누르면 지정 폴더의 파일을 확인합니다. 현재 PNG, JPG, BMP를 지원합니다."',1],
]);
function standingGuidanceCopy(source,file){
  const tokens=productionTokens(source),v=tokens.map(t=>t.v);
  const pairs=delimiterPairs(v);
  const scopes=functionScopes(v,pairs);
  const bindings=[];
  const declaredName=/^(?:r#)?[A-Za-z_]\w*$/;
  for(let i=0;i<v.length;i++){
    if(v[i]!=="let"&&v[i]!=="const")continue;
    const from=i+(v[i+1]==="mut"?2:1),name=v[from];
    if(!declaredName.test(name??""))continue;
    let start=-1,end=-1;
    for(let j=from+1;j<v.length;j++){
      if(v[j]===";"||v[j]==="}")break;
      if(pairs.has(j)){j=pairs.get(j);continue;}
      if(v[j]==="="){start=j+1;break;}
    }
    if(start<0)continue;
    for(let j=start;j<v.length;j++){
      if(v[j]===";"){end=j;break;}
      if(v[j]==="}")break;
      if(pairs.has(j))j=pairs.get(j);
    }
    if(end>=0)bindings.push({name,from,start,end,local:v[i]==="let",scope:scopes[i]});
  }
  function copyTokens(start,end,active=new Set()){
    const result=[];
    // Do not interpret arbitrary Rust data; just direct literals, format
    // literals, or a same-source static/immutable alias (including arrays).
    for(let i=start;i<end;i++){
      if(tokens[i].literal)result.push(tokens[i]);
      if(!declaredName.test(v[i]??"")||v[i+1]==="::"||v[i+1]==="(")continue;
      const match=bindings.filter(binding=>binding.name===v[i]&&(!binding.local||
        (binding.from<i&&binding.scope===scopes[i])));
      const selected=match.findLast(binding=>binding.local)??(match.length===1?match[0]:null);
      if(!selected||active.has(selected))continue;
      const nested=new Set(active);nested.add(selected);
      result.push(...copyTokens(selected.start,selected.end,nested));
    }
    return result;
  }
  const hits=[];
  for(let i=0;i<v.length;i++){
    if(tokens[i].literal&&removedStandingUiCopy.some(copy=>tokens[i].literal.includes(copy))){
      hits.push({line:tokens[i].line,rule:"user-removed UI copy must not be restored: "+tokens[i].literal});
    }
    const pos=standingGuidanceSinks.get(v[i]);
    if(pos===undefined||!["::","."].includes(v[i-1])||v[i+1]!=="("||!pairs.has(i+1))continue;
    let start=i+2,n=0;
    for(let j=start;j<=pairs.get(i+1);j++){
      if(pairs.has(j)){j=pairs.get(j);continue;}
      if(v[j]!==","&&j!==pairs.get(i+1))continue;
      if(n++===pos){
        for(const token of new Set(copyTokens(start,j))){
          const raw=token.literal;
          if(!/^(?:r#*|b)?"/.test(raw)||!/[가-힣]/.test(raw))continue;
          hits.push({line:token.line,key:file+":"+scopes[i]+":"+v[i]+":"+raw});
        }
        break;
      }
      start=j+1;
    }
  }
  return hits;
}
function auditStandingUiCopy(source,file,previous=""){
  const allowed=new Map();
  for(const [key,n] of [...carriedStandingUiCopy,...approvedStandingUiCopy])allowed.set(key,n);
  for(const hit of standingGuidanceCopy(previous,file)){
    if(hit.key)allowed.set(hit.key,(allowed.get(hit.key)||0)+1);
  }
  const failures=[];
  for(const hit of standingGuidanceCopy(source,file)){
    if(!hit.key){failures.push(hit);continue;}
    const n=allowed.get(hit.key)||0;
    if(n)allowed.set(hit.key,n-1);
    else failures.push({line:hit.line,rule:"unapproved standing UI guidance: "+hit.key});
  }
  return failures;
}
function standingUiCopySelfTest(){
  const file="new_screen.rs";
  const check=(source,previous="")=>auditStandingUiCopy(source,file,previous).length;
  const fresh='"판매 경로를 등록하세요."';
  const direct='fn show(){crate::composite_reception::intake_description(ui,'+fresh+');}';
  const constant='impl Intake{const DESCRIPTIONS:[&str;1]=['+fresh+'];} fn show(){crate::composite_reception::intake_description_slot(ui,&Intake::DESCRIPTIONS,0);}';
  const local='fn show(){let instruction=if ready{'+fresh+'}else{""};crate::composite_reception::intake_description(ui,instruction);}';
  assert.equal(check(direct),1);
  assert.equal(check(constant),1);
  assert.equal(check(local),1);
  assert.equal(check(direct,direct),0);
  assert.equal(check(direct.replace("fn show","fn other"),direct),1);
  assert.equal(check('fn show(){crate::popup::modal_master_header_in_rect(ui,r,"제목",'+fresh+',"취소",true);floating_notice::publish(ctx,"source",Tone::Error,'+fresh+');}'),0);
  const removed='fn show(){ui.label(typography::caption("'+removedStandingUiCopy[0]+'"));}';
  assert.equal(check(removed,removed),1);
  assert.equal(check('const DECLINED:&str="'+removedStandingUiCopy[0]+'";'),1);
  assert.equal(check('#[cfg(test)] mod probes{'+removed+'}'),0);
  const vatExampleCopy='fn show_table(){ui.label(typography::caption("예시용 가격표와 운임표 금액을 바꿔볼 수 있어요."));}';
  assert.equal(auditStandingUiCopy(vatExampleCopy,"settings_vat.rs","").length,1);
  assert.equal(auditStandingUiCopy('fn show_table(){ui.label(typography::body("고객에게 청구하는 총 금액"));}',"settings_vat.rs","").length,0);
  console.log("EGUI_STANDING_UI_COPY_SELFTEST",11);
}

function uiCopyBaselineReader(root,baseline=uiCopyBaseline){
  const git=(args)=>execFileSync("git",["-C",root,...args],{encoding:"utf8",maxBuffer:16*1024*1024});
  // The existing full layout workflow checks out complete history. A missing
  // baseline is a verification blocker, never a silently skipped success.
  const prefix="egui-app/src/";
  const known=new Set(git(["ls-tree","-r","--name-only","-z",baseline,"--",prefix]).split("\0").filter(Boolean));
  if(!known.size)throw Error("Missing UI copy approval baseline");
  const changed=new Set(git(["diff","--name-only","--no-renames","-z",baseline,"--",prefix]).split("\0").filter(Boolean));
  return (file,source)=>{
    const path=prefix+file;
    if(!known.has(path))return "";
    if(!changed.has(path))return source;
    return git(["show",baseline+":"+path]);
  };
}

export function audit(source,file,checkTableContracts=false,review=null,context=null){
  const tokens=context?.tokens??productionTokens(source);
  const v=tokens.map(t=>t.v);
  const hits=auditDividerContracts(tokens,file),paintUsed=new Map();
  const is=(i,pattern)=>v.slice(i,i+pattern.split(" ").length).join(" ")===pattern;
  const flag=(i,rule)=>hits.push({line:tokens[i].line,rule});
  const workflow=file==="workflow_board_ui.rs";
  const workflowOwner=file==="composite_workflow.rs";
  const workflowCalls=new Map(),workflowPaintUsed=new Map();
  const base=file==="components.rs"||file==="theme.rs"||file==="table/mod.rs";
  const managed=!base&&(tableScreens.has(file)||v.some((x,i)=>
    (x==="components"||x==="table")&&v[i+1]==="::"&&tableMarkers.has(v[i+2])));
  // Match the complete argument list so nested Rect/Stroke expressions
  // cannot turn a specific exception into a general painter exemption.
  const callEnd=open=>{
    let depth=0;
    for(let j=open;j<v.length;j++){
      if(v[j]==="(")depth++;
      if(v[j]===")"&&--depth===0)return j;
    }
    return v.length-1;
  };
  let fn="";
  for(let i=0;i<v.length;i++){
    if(v[i]==="fn"&&/^[A-Za-z_]\w*$/.test(v[i+1]??""))fn=v[i+1];
    for(const pattern of retired)if(is(i,pattern))flag(i,"retired UI entry: "+pattern);
    if(v[i+1]==="::"&&retiredControlAliases[v[i]]?.includes(v[i+2]))
      flag(i,"retired component alias: "+v[i]+"::"+v[i+2]);
    const overlayNative=["Area :: new (","Window :: new (","Modal :: new (",
      "Popup :: menu (","Popup :: context_menu (","Popup :: from_response (","Popup :: new (",
      ". context_menu (",". layer_painter (",". set_sublayer (",
      ". set_modal_layer (",". move_to_top (",
      ". order ( egui :: Order ::",". order ( Order ::",
      "Popup :: open_id (","Popup :: close_all (","Popup :: close_id ("];
    for(const pattern of overlayNative)
      if(file!=="overlay.rs"&&is(i,pattern))flag(i,"raw overlay outside shared manager: "+pattern);
    if(retiredTable.has(v[i]))flag(i,"retired table entry: "+v[i]);
    if(is(i,"Grid :: new (")&&!(file==="navigation.rs"&&fn==="date_calendar"))
      flag(i,"native Grid outside calendar owner; use shared table rendering");
    const rowOwners=restrictedRowPaint.get(v[i]);
    if(rowOwners&&file!=="table/mod.rs"&&v[i+1]==="("&&v[i-1]!=="fn"&&
       !rowOwners.has(file+":"+fn))
      flag(i,"low-level table row owner bypass: "+v[i]);
    if(!base&&is(i,"components ::")&&["management_fixed_table_scroll_area","management_register_list_scroll_area","virtual_fixed_rows","management_master_header_begin"].includes(v[i+2]))
      flag(i,"retired screen table assembly: "+v[i+2]);
    for(const [pattern,owners] of extractedControlOwners)
      if(is(i,pattern)&&!owners.has(file+":"+fn))
        flag(i,"raw control outside owning constructor: "+pattern);
    for(const [pattern,owner] of ownedControls)
      if(is(i,pattern)&&file+":"+fn!==owner)
        flag(i,"raw control outside owning component: "+pattern);
    // Only this exact computed alpha-compositing expression is derived from
    // existing semantic tokens rather than an authored screen-local palette.
    const derivedHighlightColor=file==="highlight/mod.rs"&&fn==="composite_opaque"&&
      is(i,"Color32 :: from_rgb ( mix ( r , rest . r ( ) ) , mix ( g , rest . g ( ) ) , mix ( b , rest . b ( ) ) )");
    if(file!=="theme.rs"&&!(file==="highlight/mod.rs"&&fn==="composite_opaque"&&is(i,"Color32 :: from_rgb ("))&&!derivedHighlightColor&&paletteConstructors.some(name=>is(i,"Color32 :: "+name+" (")))
      flag(i,"local color construction; define a semantic theme token");
    if(file!=="typography.rs"){
      if(is(i,"RichText :: new ("))
        flag(i,"raw text styling outside typography");
      // Named semantic font-size tokens are valid for custom painting.
      // Literal font sizes and new monospace faces bypass the font roles.
      if(["new","proportional","monospace"].some(name=>is(i,"FontId :: "+name+" ("))
        && /^\d/.test(v[i+4]??""))
        flag(i,"literal font size outside typography");
      if(is(i,"FontId :: monospace (")&&!/^\d/.test(v[i+4]??""))
        flag(i,"local monospace font; use typography data-value roles");
    }
    if(is(i,". set_fonts (")&&file!=="typography.rs")
      flag(i,"global font installation outside typography");
    if(is(i,". set_style (")&&file!=="typography.rs"&&file!=="theme.rs"&&
       !(file==="checkbox/mod.rs"&&fn==="checkbox"&&is(i,". set_style ( original_style )")))
      flag(i,"global style installation outside shared theme");
    if(workflow||(workflowOwner&&compactWorkflowScopes.has(fn))){
      const fixed=is(i,"button :: workflow_fixed_action (");
      const wrapper=["workflow_menu","workflow_primary_at","workflow_signals"].includes(v[i])
        &&v[i+1]==="("&&v[i-1]!=="fn";
      if(fixed||wrapper){
        const key=fn+":"+(fixed?"workflow_fixed_action":v[i]);
        const count=(workflowCalls.get(key)||0)+1;
        workflowCalls.set(key,count);
        if(!workflowOwner)flag(i,"workflow fixed action belongs to the composite owner: "+key);
        else if(!Object.hasOwn(workflowContracts,key)){
          if(review!==null)review.push({line:tokens[i].line,rule:"workflow action call changed: "+key});
          else flag(i,"unexpected workflow action call: "+key);
        }
      }
      const local=v[i]==="."&&workflowPaintMethods.has(v[i+1])&&v[i+2]==="(";
      const themed=(is(i,"theme ::")||is(i,"button ::"))&&workflowThemePaintMethods.has(v[i+2])&&v[i+3]==="(";
      if(local||themed){
        const start=local?i+1:i+2;
        const fingerprint=v.slice(start,callEnd(start+1)+1).join(" ");
        const key=fn+":"+fingerprint;
        const count=(workflowPaintUsed.get(key)||0)+1;
        workflowPaintUsed.set(key,count);
        // Moved compact paint belongs only to composite_workflow. The
        // board's old allowance cannot authorize a recreated renderer.
        const allowance=workflowOwner===compactWorkflowScopes.has(fn)?(workflowPaintAllowance.get(key)||0):0;
        if(count>allowance){
          const scope=fn+":"+v[start]+" (";
          if(review!==null&&workflowOwner===compactWorkflowScopes.has(fn)&&[...workflowPaintAllowance.keys()].some(k=>k.startsWith(scope)))
            review.push({line:tokens[i].line,rule:"review changed existing workflow paint: "+key});
          else flag(i,"raw workflow action/paint: "+v[start]+"; use shared workflow renderer");
        }
      }
      if(is(i,"button :: paint_workflow_auxiliary_content ("))
        flag(i,"workflow auxiliary glyph outside shared renderer");
    }
    if(managed){
      if(is(i,"theme :: TABLE_ROW_ALT_BG"))
        flag(i,"local table stripe color; use shared row fill");
      const localPaint=v[i]==="."&&tablePaintMethods.has(v[i+1])&&v[i+2]==="(";
      const genericPaint=is(i,"theme ::")&&
        ["paint_bordered_surface","paint_surface_outline","paint_soft_rule"].includes(v[i+2])&&v[i+3]==="(";
      if(localPaint||genericPaint){
        const start=localPaint?i+1:i+2;
        const fingerprint=v.slice(start,callEnd(start+1)+1).join(" ");
        const key=file+":"+fn+":"+fingerprint;
        const count=(paintUsed.get(key)||0)+1;paintUsed.set(key,count);
        if(count>(paintAllowance.get(key)||0)){
          const scope=file+":"+fn+":"+v[start]+" (";
          if(review!==null&&[...paintAllowance.keys()].some(k=>k.startsWith(scope)))
            review.push({line:tokens[i].line,rule:"review changed existing non-table paint: "+key});
          else flag(i,"raw table painter: "+v[start]+"; use shared table rendering");
        }
      }
      if(is(i,"from_fn (")){
        const body=v.slice(i+2,callEnd(i+1)).join(" ");
        if(/Rect :: (?:from_min_size|from_min_max|from_center_size|from_two_pos)/.test(body))
          flag(i,"local table cell geometry; use management_table_cells");
      }
    }
    if(!base){
      for(const pattern of controls)if(is(i,pattern)&&
        !(file==="overlay.rs"&&pattern==="Window :: new (")&&
        !(file==="card/mod.rs"&&fn==="preview_surface_frame"&&pattern==="Frame :: new (")&&
        !extractedControlOwners.has(pattern))
        flag(i,"raw shared control: "+pattern);
      for(const pattern of [". on_hover_text (",". on_hover_text_at_pointer ("])
        if(is(i,pattern)&&!(file==="ui_primitives.rs"&&
           fn==="overflow_tooltip"&&pattern===". on_hover_text ("))
          flag(i,"raw divider/tooltip: "+pattern);
      if(headerScreens.has(file)&&is(i,"theme :: TABLE_HEADER_OUTLINE"))
        flag(i,"local managed header outline");
    }
    if(scrollConstructors.some(name=>is(i,"ScrollArea :: "+name+" (")) &&
       !(file==="scrollbar/mod.rs"&&fn==="scroll_area"))
      flag(i,"raw scroll constructor outside shared scroll_area");
    if(file==="components.rs"){
      if(is(i,". on_hover_text (")||is(i,". on_hover_text_at_pointer ("))
        flag(i,"tooltip outside shared overflow policy");
    }
  }
  if(workflowOwner&&checkTableContracts){
    for(const [key,required] of Object.entries(workflowContracts)){
      const count=workflowCalls.get(key)||0;
      if(count<required)hits.push({line:1,rule:"missing shared workflow contract: "+
        key+" ("+count+"/"+required+")"});
    }
  }
  if(checkTableContracts&&requiredTableContractFiles().has(file)){
    hits.push(...auditTableCallCounts(context??tableParse(source,file,tokens),file));
  }
  return hits;
}

// Composite controls have a stricter scoped contract than generic primitive
// searches. Required calls are counted by file, function and namespace;
// a replacement elsewhere or in a test cannot satisfy the contract.
// IHC admission is part of the existing composition registry and audit.
const ihcCompositionBaseline="bc9451864e55e19f899cafbce577b81fc3b16598";
const compositionStrict=Symbol("reviewed composition");
function reviewedComposition(calls,kind="role"){
  if(!["role","modal"].includes(kind))throw Error("Invalid composition kind");
  if(!Object.entries(calls).some(([role,n])=>Object.hasOwn(compositionRoles,role)&&Number.isInteger(n)&&n>0))throw Error("Reviewed composition requires an existing positive role");
  return Object.defineProperty(calls,compositionStrict,{value:kind});
}
const compositionRoles={
  "popup::modal_window":"window","popup::nested_modal_window":"window",
  "popup::bounded_modal_window":"window",
  // Closed decision entry owns its window, workspace, body and action roles.
  "popup::show_delete_confirmation":"root",
  "popup::fixed_form_editor_window":"workspace","popup::modal_editor_workspace":"workspace",
  "popup::modal_flow_workspace":"workspace","popup::modal_flow_workspace_measured":"workspace",
  "ui_layout::management_scroll_page":"root","ui_layout::search_body":"root-body",
  "ui_layout::search_detail_form":"root-body","checkbox::compact_choice_group":"root",
  "settings_layout::editor_sections":"body","settings_layout::transfer_form":"body",
  "popup::modal_section_stack":"body",".fixed_form_region":"body",
  ".body_region":"body",".scroll_region":"body",".toolbar_list_region":"body",".toolbar_body_region":"body",
  "ui_layout::fixed_result_viewport":"body","table::registry_table":"body",
  "table::registry_table_reserved_rows":"body","table::registry_table_min_rows":"body","table::registry_table_reserved_rows_with_budget":"body",
  "table::management_readonly_table":"body"
};
const compositionRootNames=new Map(Object.entries(compositionRoles)
  .filter(([,kind])=>kind!=="body").map(([role])=>[role.split("::")[1],role]));
const compositionEntryRaw=new Set(["vertical","horizontal","horizontal_wrapped","label","add_space","allocate_ui","allocate_ui_with_layout","painter","set_width","set_min_width","set_max_width"]);
function compositionParse(source,tokens=productionTokens(source)){
  const v=tokens.map(t=>t.v),pairs=delimiterPairs(v),scopes=functionScopes(v,pairs);
  return {tokens,v,pairs,scopes};
}
function compositionIndex(file,parsed){
  const {tokens,v,pairs,scopes}=parsed;
  const calls=new Map(),functions=new Set(),segments=new Map(),raw=new Map(),dead=[],shadow=new Set();
  let last="",braceDepth=0;
  for(let i=0;i<v.length;i++){
    if(v[i]==="{")braceDepth++;
    else if(v[i]==="}")braceDepth--;
    const fn=scopes[i];
    if(fn){functions.add(fn);if(last!==fn)segments.set(fn,(segments.get(fn)||0)+1);}
    last=fn;
    if(tokens[i].kind==="literal")continue;
    if((v[i]==="if"||v[i]==="while")&&v[i+1]==="false"&&v[i+2]==="{"&&pairs.has(i+2))dead.push([i+2,pairs.get(i+2)]);
    if((v[i]==="mod"||v[i]==="as")&&["popup","ui_layout","checkbox","table","settings_layout"].includes(v[i+1])){
      // settings_view owns the real external settings_layout module. Admit
      // only its existing module-level declaration, never aliases or inline modules.
      const realSettingsOwner=file==="settings_view.rs"&&!fn&&
        v.slice(i-4,i+3).join(" ")==="pub ( crate ) mod settings_layout ;";
      // The crate root declares these actual external owner modules. Inline,
      // nested or aliased modules can still shadow the shared owner.
      const realMainOwner=file==="main.rs"&&braceDepth===0&&v[i]==="mod"&&v[i+2]===";"&&
        ["popup","ui_layout","checkbox","table"].includes(v[i+1]);
      if(!realSettingsOwner&&!realMainOwner)shadow.add(v[i+1]);
    }
    if(v[i-1]==="."&&compositionEntryRaw.has(v[i])&&callOpen(v,pairs,i+1)>=0&&fn)raw.set(fn,tokens[i].line);
    if(v[i-1]==="fn")continue;
    const name=v[i],root=compositionRootNames.get(name),qualified=v[i-1]==="::"?v[i-2]+"::"+name:null;
    const method=v[i-1]==="."?"."+name:null,open=callOpen(v,pairs,i+1);
    if(root&&file===roleOwnerFiles[root.split("::")[0]])continue;
    const role=root&&(open<0||qualified!==root)?"alias:"+root:
      open>=0?(Object.hasOwn(compositionRoles,qualified??"")?qualified:Object.hasOwn(compositionRoles,method??"")?method:null):null;
    if(!role)continue;
    const scope=file+":"+fn;
    if(!calls.has(scope))calls.set(scope,new Map());
    const group=calls.get(scope);
    if(!group.has(role))group.set(role,[]);
    group.get(role).push({index:i,end:open>=0?pairs.get(open):i,line:tokens[i].line,receiver:v[i-2]});
  }
  return {calls,functions,segments,raw,dead,shadow,parsed};
}
function compositionAdmission(file,now,old,contracts=compositeContracts){
  const hits=[],get=(m,r)=>m?.get(r)??[],count=(m,r)=>get(m,r).length;
  const roots=[...compositionRootNames.values()];
  const strict=Object.keys(contracts).filter(s=>s.startsWith(file+":")&&contracts[s][compositionStrict]);
  const candidates=new Set([...now.calls.keys(),...strict]);
  if(old)for(const [fn,line] of now.raw)
    if(!old.functions.has(fn)&&/^(?:show(?:_|$)|draw(?:_|$)|render(?:_|$))/.test(fn)&&!contracts[file+":"+fn]?.[compositionStrict])
      hits.push({line,rule:"composition admission "+file+":"+fn+": new raw screen entry requires reviewed composition"});
  for(const scope of candidates){
    const group=now.calls.get(scope),previous=old?.calls.get(scope),registered=contracts[scope],kind=registered?.[compositionStrict];
    const flag=(r,rule)=>hits.push({line:get(group,r)[0]?.line??1,rule:"composition admission "+scope+": "+rule});
    for(const [role,uses] of group??[])
      if(role.startsWith("alias:")&&(kind||old&&uses.length>count(previous,role)))flag(role,"direct qualified owner required: "+role.slice(6));
    const fresh=old?roots.filter(r=>count(group,r)>count(previous,r)):[];
    if(!kind){if(fresh.length)flag(fresh[0],"register reviewedComposition in existing compositeContracts");continue;}
    const fn=scope.slice(file.length+1);
    if(!now.functions.has(fn))flag("","registered function missing");
    if((now.segments.get(fn)??0)>1)flag("","ambiguous function scope");
    for(const role of Object.keys(compositionRoles)){
      const actual=count(group,role),expected=registered[role]??0;
      if(actual!==expected)flag(role,"role count must match registered "+role);
      for(const use of get(group,role)){
        if(now.dead.some(([a,b])=>use.index>a&&use.index<b))flag(role,"constant-dead composition call");
        if(role.includes("::")&&now.shadow.has(role.split("::")[0]))flag(role,"local owner namespace shadow");
      }
    }
    const workspaces=Object.keys(compositionRoles).filter(r=>compositionRoles[r]==="workspace").flatMap(r=>get(group,r));
    const windows=Object.keys(compositionRoles).filter(r=>compositionRoles[r]==="window").flatMap(r=>get(group,r));
    const bodies=Object.keys(compositionRoles).filter(r=>["body","root-body"].includes(compositionRoles[r])).flatMap(r=>get(group,r).map(use=>({...use,role:r})));
    if(kind==="modal"||workspaces.length||windows.length){
      if(!workspaces.length||!bodies.length)flag("","reviewed workspace and body required");
      const {v}=now.parsed;
      for(const w of workspaces){
        const nested=bodies.filter(b=>b.index>w.index&&b.end<w.end);
        if(!nested.length)flag("","registered body must be inside workspace call");
        const closure=v.slice(w.index,w.end).findIndex((x,i,a)=>x==="|"&&/^[A-Za-z_]\w*$/.test(a[i+1]??"")&&a[i+2]==="|");
        if(closure>=0){
          const receiver=v[w.index+closure+1];
          for(const b of nested)if([".fixed_form_region",".body_region",".scroll_region",".toolbar_list_region",".toolbar_body_region"].includes(b.role)&&b.receiver!==receiver)flag(b.role,"body must use workspace callback receiver");
        }
      }
    }
  }
  return hits;
}
function compositionAdmissionSelfTest(){
  const file="new_editor.rs",body="master.fixed_form_region(id,height,draw);";
  const good="fn show(){popup::modal_window(ctx);popup::modal_flow_workspace(ui,|master|{"+body+"});}";
  const rules={[file+":show"]:reviewedComposition({"popup::modal_window":1,"popup::modal_flow_workspace":1,".fixed_form_region":1},"modal")};
  const check=(s,b="",r=rules,f=file)=>compositionAdmission(f,compositionIndex(f,compositionParse(s)),compositionIndex(f,compositionParse(b)),r);
  const compact="fn options(){checkbox::compact_choice_group(ui,values,draw);}";
  const list="fn show(){popup::bounded_modal_window(ctx);popup::modal_flow_workspace(ui,|master|{master.toolbar_list_region(id,height,draw);});}";
  const listRules={[file+":show"]:reviewedComposition({"popup::bounded_modal_window":1,"popup::modal_flow_workspace":1,".toolbar_list_region":1},"modal")};
  const settingsFile="settings_view.rs",settingsSource="pub(crate) mod settings_layout; fn show(){popup::fixed_form_editor_window(ctx,|workspace|{settings_layout::editor_sections(workspace);});}";
  const settingsRules={[settingsFile+":show"]:reviewedComposition({"popup::fixed_form_editor_window":1,"settings_layout::editor_sections":1},"modal")};
  const deletion="fn show(){popup::show_delete_confirmation(ctx,area,id,title,label,can_cancel,can_delete,body_style,draw);}";
  const deleteRules={[file+":show"]:reviewedComposition({"popup::show_delete_confirmation":1})};
  const cases=[
    ["closed delete normal",check(deletion,"",deleteRules),false],
    ["closed delete unregistered",check(deletion,"",{}),true],
    ["closed delete removed",check("fn show(){}",deletion,deleteRules),true],
    ["closed delete wrong owner",check(deletion.replace("popup::","fake::"),"",deleteRules),true],
    ["closed delete dead",check(deletion.replace("popup::","if false {popup::").replace(";}",";}}"),"",deleteRules),true],
    ["real settings owner declaration",check(settingsSource,"",settingsRules,settingsFile),false],
    ["inline settings owner shadow",check(settingsSource.replace("mod settings_layout;","mod settings_layout {}"),"",settingsRules,settingsFile),true],
    ["aliased settings owner shadow",check(settingsSource.replace("pub(crate) mod settings_layout;","use fake as settings_layout;"),"",settingsRules,settingsFile),true],
    ["bounded list normal",check(list,"",listRules),false],
    ["bounded list wrong receiver",check(list.replace("master.toolbar_list_region","other.toolbar_list_region"),"",listRules),true],
    ["bounded list old window",check(list.replace("bounded_modal_window","modal_window"),"",listRules),true],
    ["bounded list missing region",check(list.replace("master.toolbar_list_region(id,height,draw);",""),"",listRules),true],
    ["normal",check(good),false],["unchanged strict",check(good,good),false],["legacy unchanged",check(good,good,{}),false],
    ["unregistered",check(good,"",{}),true],["missing body",check(good.replace(body,"")),true],
    ["same root body removed",check(good.replace(body,""),good),true],["removed function",check("fn other(){}",good),true],
    ["other function",check(good.replace(body,"")+" fn other(){"+body+"}"),true],
    ["outside workspace",check(good.replace(body,"").replace("});}","});"+body+"}")),true],
    ["wrong namespace",check(good.replace("popup::modal_window","fake::modal_window")),true],
    ["alias",check(good.replace("popup::modal_window(ctx);","use crate::popup::modal_window as w;w(ctx);")),true],
    ["duplicate",check(good.replace("popup::modal_window(ctx);","popup::modal_window(ctx);popup::modal_window(ctx);")),true],
    ["missing registration",check(good,"",{[file+":show"]:reviewedComposition({"popup::modal_window":1,"popup::modal_flow_workspace":1},"modal")}),true],
    ["comment",check(good.replace(body,"// "+body+"\n")),true],
    ["cfg test",check("#[cfg(test)] mod tests {"+good+"}","",{}),false],
    ["test filename",check(good,"",{},"live_editor_tests.rs"),true],
    ["dead",check(good.replace(body,"if false {"+body+"}")),true],
    ["receiver",check(good.replace("master.fixed_form_region","other.fixed_form_region")),true],
    ["shadow",check("mod popup{} "+good),true],
    ["crate root owner declaration",check("mod popup; "+good,"",{"main.rs:show":rules[file+":show"]},"main.rs"),false],
    ["crate root inline shadow",check("mod popup{} "+good,"",{"main.rs:show":rules[file+":show"]},"main.rs"),true],
    ["nested external shadow",check("mod nested{mod popup;} "+good,"",{"main.rs:show":rules[file+":show"]},"main.rs"),true],
    ["raw",check("fn show(){ui.vertical(|u|{u.label(\"x\");});}","",{}),true],
    ["compact normal",check(compact,"",{[file+":options"]:reviewedComposition({"checkbox::compact_choice_group":1})}),false],
    ["compact unregistered",check(compact,"",{}),true],
    ["ambiguous",check("impl A{"+good+"} impl B{fn show(){}}"),true]
  ];
  for(const [name,hits,reject] of cases)assert.equal(hits.length>0,reject,name);
  console.log("IHC_COMPOSITION_ADMISSION_SELFTEST",cases.length);
}

const compositeContracts = {
  "settings_vat.rs:show_table_scope":reviewedComposition({"table::registry_table_reserved_rows":1}),
  "freight_manager.rs:show_page":reviewedComposition({"ui_layout::management_scroll_page":1,"popup::show_delete_confirmation":1,"table::registry_table":1}),
  "freight_manager.rs:show_basis_chooser":reviewedComposition({
    "popup::bounded_modal_window":1,"popup::modal_flow_workspace":1,".body_region":1,"ui_layout::fixed_row":1,
    "table::registry_table_reserved_rows_with_budget":2
  },"modal"),
  "freight_manager.rs:show_combination_modal":reviewedComposition({
    "popup::bounded_modal_window":1,"popup::modal_flow_workspace":1,".fixed_form_region":1,".body_region":1
  },"modal"),
  "freight_manager.rs:show_combination_detail":reviewedComposition({"table::registry_table_reserved_rows_with_budget":1}),
  "dropdown/mod.rs:management_input_suggestions":{"scrollbar::fixed_result_viewport":1},
  "ui_layout.rs:fixed_row":{"geometry::fixed_detached_row":1},
  "ui_layout.rs:fixed_result_viewport":{"scrollbar::fixed_result_viewport":1},
  "scrollbar/mod.rs:fixed_result_viewport":{"fixed_native_viewport":1},
  "scrollbar/mod.rs:fixed_native_viewport":{"geometry::fixed_detached_row":1,"geometry::reserve_min_height":1,"scroll_area":1,".auto_shrink":1},
  "scrollbar/mod.rs:fixed_form_viewport":{"fixed_native_viewport":1,"apply_management_scroll_role":1,"fixed_form_content_width":1,".apply_shared_width":1},
  "popup/mod.rs:fixed_form_region":{".body_region":1,"scrollbar::fixed_form_viewport":1},
  "popup/mod.rs:bounded_modal_window":{"modal_bounded_content_width":1,"modal_window":1,".default_width":1,".min_width":1,".max_width":1},
  "popup/mod.rs:toolbar_list_region":{".toolbar_body_region":1,"scrollbar::fixed_result_viewport":1},
  "popup/mod.rs:toolbar_body_region":{"modal_body_height_budget":1,"modal_master_header_with_toolbar_height":1,".body_region":1},
  "table/mod.rs:registry_table_reserved_rows_with_budget":{"registry_table_reserved_rows":1,"geometry::fixed_detached_row":1,"registry_table_inner":1},
  "popup/mod.rs:header_with_status_actions":{".header_with_toolbar":1,"button::action":1,"ui_primitives::truncated_label":1,"typography::caption":1},
  "ui_layout/geometry.rs:fixed_detached_row":{".shared_allocate_exact_size":1,".new_child":1,".restrict_shared_clip":1},
  "table/mod.rs:worksheet_money_text":{".with_shared_clip":1,".text":1,"typography::management_table_money_font":1},
  "table/mod.rs:worksheet_money_field":{"input::money_field_with_unit":1},
  "table/mod.rs:worksheet_money_amount":{"input::money_unit_left":1,".with_shared_clip":1},
  "table/mod.rs:product_variant_cell":{"control_cell":1},
  "table/mod.rs:worksheet_money_cell":{"money_editor_rects":1,"control_cell":1},
  "table/mod.rs:product_link_cell":{"control_cell":1},
  "table/mod.rs:export_history_action_cell":{"control_cell":1},
  "table/mod.rs:history_order_action_cell":{"control_cell":1},
  "table/mod.rs:history_shipment_action_cell":{"control_cell":1},
  "settings_view.rs:show_sender_modal":{".draw":1,"popup::fixed_form_editor_window":1,"settings_layout::editor_sections":1,"settings_layout::transfer_dialog":1,"settings_layout::transfer_form":1,"settings_layout::transfer_summary":1,"settings_layout::transfer_choices":1,"settings_layout::transfer_target":1,"settings_layout::transfer_status":2},
  "ui_layout.rs:management_toolbar_slot":{"toolbar_slot":1},
  "ui_layout.rs:freight_assignment_toolbar_slot":{"toolbar_slot":1,"management_toolbar_trailing_rect":1,"apply_spacing_role":1},
  "ui_layout.rs:toolbar_slot":{".scope_builder":1,".restrict_shared_clip":1,".apply_shared_width":1,"set_fixed_height":1},
  "table/mod.rs:freight_selector_cell":{"control_cell":1},
  "table/mod.rs:freight_settings_cell":{"control_cell":1},
  "freight_manager.rs:freight_history_table":{"status_notice::management_body_state_overlay":1},
  "workflow_board_ui.rs:group_frame":{"composite_workflow::workflow_compact_rows":1,"composite_workflow::workflow_header":1,"composite_workflow::workflow_action_line":1,"composite_workflow::workflow_summary":1,"composite_workflow::workflow_details":1,"composite_workflow::workflow_shipment_hit":1},
  "workflow_board_ui.rs:pending_frame":{"composite_workflow::workflow_compact_rows":1,"composite_workflow::workflow_header":1,"composite_workflow::workflow_action_line":1,"composite_workflow::workflow_summary":1,"composite_workflow::workflow_details":1,"composite_workflow::workflow_shipment_hit":2},
  "workflow_board_ui.rs:compact_card_visible":{"composite_workflow::compact_card_height":2},
  "workflow_board_ui.rs:reserve_compact_card":{"composite_workflow::compact_card_height":1},
  "composite_workflow.rs:compact_card_height":{"compact_band_height":1},
  "composite_workflow.rs:workflow_compact_rows":{"compact_band_height":1,".shared_allocate_exact_size":1,"card::paint_workflow_band_divider":1},
  "composite_workflow.rs:workflow_action_line":{"workflow_primary_at":1,"workflow_signals":1},
  "composite_workflow.rs:workflow_summary":{"workflow_compact_summary":1},
  "composite_workflow.rs:workflow_menu":{"button::workflow_fixed_action":1,"overlay::show_menu":1,"button::action":2},
  "composite_workflow.rs:workflow_primary_at":{"button::workflow_fixed_action":1,"primary_release_inside":1},
  "composite_workflow.rs:workflow_compact_summary":{"workflow_compact_money":1,"ui_primitives::overflow_region_tooltip":2,".galley":2},
  "order_history_manager.rs:history_line_height":{"table::history_detail_geometry":1,"table::shipment_detail_product_galley":1,"table::shipment_detail_block_height":1},
  "order_history_manager.rs:paint_history_branch":{"table::history_detail_geometry":1},
  "order_history_manager.rs:show_page":{"table::history_detail_geometry":1},
  "table/mod.rs:history_detail_geometry":{"shipment_detail_content":1,"shipment_detail_cells":1},
  "table/mod.rs:history_detail_product_text":{"shipment_detail_product_galley":1,"paint_shipment_detail_products":1},
  "table/mod.rs:history_data_text":{"history_data_text_with_state":1},
  "table/mod.rs:history_data_text_with_state":{"paint_table_galley":1},
  "table/mod.rs:history_center_text":{"paint_table_galley":1},
  "table/mod.rs:history_caption_text":{"paint_table_galley":1},
  "table/mod.rs:history_data_tooltip":{"history_text_overflow":1,"overflow_region_tooltip":1},
  "table/mod.rs:history_amount_cell":{"history_data_text_with_state":2,"history_caption_text":1,"overflow_region_tooltip":1},
  "table/mod.rs:reception_item_layout":{"management_table_data_width":1,".shared_allocate_exact_size":1,"reception_item_columns":1},
  "table/mod.rs:reception_item_row_layout":{"reception_item_layout":1,"reception_item_text_clip":1,"highlight::item_cell_rect":1},
  "table/mod.rs:reception_item_value":{"text_fit::cached_reception_product":1,"text_fit::reception_compact_quantity":1,"paint_reception_money_value":1,"paint_editable_cell_text":1},
  "table/mod.rs:paint_reception_money_value":{"text_fit::reception_pending_money_marker":1,"paint_reception_numeric_text":1,"paint_editable_cell_text":1},
  "table/mod.rs:reception_charge_value":{"paint_reception_money_value":1},
  "table/mod.rs:reception_items_header_impl":{"reception_item_layout":1,"reception_item_text_clip":1,"header_finish":1},
  "freight_manager.rs:show_groups":{"table::management_data_cell":2,"table::management_category_cell":1,"table::freight_selector_cell":1,"table::freight_settings_cell":1,"status_notice::management_body_state_overlay":1,"ui_layout::freight_assignment_toolbar_slot":2},
  "freight_manager.rs:show_rates":{"table::management_data_cell":2,"table::management_membership_cell":1,"status_notice::management_body_state_overlay":1},
  "freight_manager.rs:show_history":{"table::management_shortened_data_cell":9},
  "settings_view.rs:channel_row_menu":{"table::registry_actions":1,"overlay::show_menu":1,"button::action":2,"button::action_with_min_width":1},
  "settings_view.rs:show_channel_delete_confirmation":reviewedComposition({"popup::show_delete_confirmation":1}),
  "freight_manager.rs:show_amount_delete_confirmation":reviewedComposition({"popup::show_delete_confirmation":1}),
  "freight_manager.rs:show_amount_registry":reviewedComposition({"popup::bounded_modal_window":1,"popup::modal_flow_workspace":1,".header_with_status_actions":1,".toolbar_body_region":1,"table::registry_table_reserved_rows_with_budget":1},"modal"),
  "freight_manager.rs:show_amount_tariff_editor":{"popup::fixed_form_editor_window":1,"settings_layout::editor_sections":1,"settings_layout::detail_actions":1},
  "table/mod.rs:management_shortened_data_cell":{"management_data_content":1,"paint_management_text_cell":1},
  "table/mod.rs:management_category_cell":{"management_data_content":1,"typography::fit_category_path":1,".galley":2,"overflow_region_tooltip":1},
  "table/mod.rs:management_membership_cell":{"management_data_content":1,"group_product_preview":1,"paint_management_text_cell":1},
  "excel_manager.rs:management_items_table":{"table::management_data_cell":2},
  "excel_manager.rs:show_page":{"table::management_data_cell":6,"table::export_history_action_cell":1},
  "daily_settlement_manager.rs:report_table":{"table::management_data_cell":1},
  "product_manager.rs:product_scope_cell":{"table::management_data_cell":1},
  "product_manager.rs:show_catalog_surface":{"table::management_data_cell":6,"product_scope_cell":4,"table::management_status_cell":2,"table::worksheet_money_text":1,"table::worksheet_money_field":1,"table::product_variant_cell":1,"table::worksheet_money_cell":1,"table::product_link_cell":1},
  "table/mod.rs:management_data_cell":{"management_data_content":1,"paint_management_text_cell_with_state":1},
  "table/mod.rs:management_status_cell":{"management_data_content":1,"paint_management_status_cell":1},
  "settings_view.rs:show_account_transfer":{"settings_layout::transfer_dialog":1,"settings_layout::transfer_form":1,"settings_layout::transfer_summary":1,"settings_layout::transfer_choices":1,"settings_layout::transfer_target":1,"settings_layout::transfer_status":1,"settings_layout::transfer_error":1},
  "settings_view.rs:show_dispatch_modal":{"popup::fixed_form_editor_window":1,"settings_layout::detail_actions":1,"settings_layout::fulfillment_choices":1,"settings_layout::editor_sections":1,"settings_layout::transfer_dialog":1,"settings_layout::transfer_form":1,"settings_layout::transfer_summary":1,"settings_layout::transfer_choices":1,"settings_layout::transfer_target":1,"settings_layout::transfer_error":1},
  "settings_view.rs:show_price_tiers":{"settings_layout::card_surface":1,"settings_layout::card_header":1,"settings_layout::card_save_footer":1},
  "settings_view.rs:show_page":{"ui_layout::management_scroll_page":1,"settings_layout::page_width":1},
  "settings_view.rs:show_basic":{"ui_layout::management_scroll_page":1,"settings_layout::page_width":1},
  "settings_layout.rs:page_width":{".apply_shared_width":1},
  "address_search_popup.rs:show":{"ui_layout::search_detail_geometry":1,"ui_layout::search_body":1,"ui_layout::search_input_row":1,"ui_layout::search_status_row":1,"ui_layout::search_result_viewport":1,"ui_layout::search_result_row":1},
  "address_search_popup.rs:detail_controls":reviewedComposition({"ui_layout::search_detail_form":1}),
  "settings_layout.rs:editor_sections":{".fixed_form_region":1,"editor_control_min":1,"editor_label_width":1,"popup::measured_form_grid":1,"popup::modal_section_stack":1,"ui_layout::fixed_status_slot":1},
  "settings_layout.rs:transfer_dialog":{".fixed_form_region":1,"popup::fixed_form_editor_window":1,".footer":1},
  "settings_view.rs:show_business_modal":{"settings_layout::business_lookup_controls":1,".draw":1,"popup::fixed_form_editor_window":1,"settings_layout::editor_sections":1},
  "settings_view.rs:show_channel_modal":reviewedComposition({"popup::fixed_form_editor_window":1,"settings_layout::editor_sections":1,"settings_layout::managed_directory_controls":1},"modal"),
  "settings_layout.rs:address_search_controls":{"input_action_controls":1,"input::flexible_text_field_with_required":1},
  "settings_layout.rs:postcode_search_controls":{"input_action_controls":1,"input::flexible_text_field":1},
  "settings_view.rs:address_search_field_with_required":{"settings_layout::address_search_controls":1},
  "settings_view.rs:postcode_search_field":{"settings_layout::postcode_search_controls":1},
  "client_manager.rs:editor_fields":{"popup::measured_form_grid":1},
  "client_manager.rs:editor_fields_in_grid":{"Self::compact_contact_and_address":1},
  "client_manager.rs:dispatch_sender_fields":{"Self::compact_contact_and_address":1},
  "client_manager.rs:compact_contact_and_address":{"worksheet_labeled_grid(":1,"worksheet_labeled_grid_row(":2,"delivery_contact_row(":1},
  "client_manager.rs:show_dispatch_sender_editor":reviewedComposition({"popup::nested_modal_window":1,"popup::modal_flow_workspace":1,".fixed_form_region":1},"modal"),
  "settings_layout.rs:business_lookup_controls":{"input_action_controls":1,"input::fixed_hyphen_field":1},
  "settings_layout.rs:input_action_controls":{".button_width":1,".render":1,".with_layout":1,"button::action_with_min_width":1},
  "settings_layout.rs:button_width":{".button_width_at":1},
  "settings_layout.rs:button_width_at":{"button::registry_action_width_at":1},
  "settings_layout.rs:fulfillment_choices":reviewedComposition({"popup::modal_grid_row":1,"checkbox::compact_choice_group":1}),
  "settings_layout.rs:fulfillment_choice_height":{"checkbox::compact_choice_layout":1},
  "settings_layout.rs:dispatch_editor_body_height":{"fulfillment_choice_height":1},
  "checkbox/mod.rs:compact_choice_group":{"compact_choice_placement":1,"compact_group":1,".apply_shared_width":1,"checkbox":1},
  "settings_layout.rs:transfer_choices":{"ui_layout::fixed_row_with_deferred_trailing":1,"popup::modal_body_pair_with_gap":1},
  "settings_layout.rs:transfer_summary":{"ui_layout::fixed_row":1},
  "settings_layout.rs:transfer_status":{"ui_layout::fixed_row":1,"ui_primitives::overflow_tooltip":1},
  "ui_layout.rs:fixed_row_with_deferred_trailing":{"fixed_row":1},
  "ui_layout.rs:management_scroll_page":{"scroll_area":1},
  "settings_layout.rs:card_save_footer":{"ui_layout::fixed_row":1,"button::action":1},
  "settings_view.rs:show_dispatch_locations":{"settings_registry::show":1,"settings_registry::detail_rows":1},
  "settings_catalog.rs:show_catalog_registry":{"settings_registry::show":1,"settings_registry::detail_rows":1},
  "settings_view.rs:show_channel_registry":{"settings_registry::show":1,"settings_registry::detail_rows":1},
  "settings_view.rs:show_sender_registry":{"settings_registry::show":1,".sender_registry_rows":1},
  "settings_view.rs:sender_registry_rows":{"settings_registry::detail_rows":1},
  "settings_layout.rs:managed_directory_controls":{"input_action_controls":1,"dropdown::management_dropdown":1},
  "settings_view.rs:show_accounts":{"settings_registry::show":1,".show_account_rows":1},
  "settings_view.rs:show_account_rows":{"settings_registry::rows":1,"settings_registry::actions":1,"account_fields::edit_registry_cell":1,".delete":1,".transfer":1},
  "settings_registry.rs:show":{"settings_layout::card_surface":1,"settings_layout::card_header":1,"settings_layout::card_save_footer":1},
  "settings_layout.rs:card_surface":{"card::measured_management_section_card":1,".apply_shared_width":1},
  "settings_layout.rs:card_header":{"ui_layout::fixed_row":1,"settings_help::card_heading":1,"button::action":1,"ui_primitives::section_divider_with_top_gap":1},
  "settings_registry.rs:rows":{"table::registry_table_reserved_rows":1,"measured_action_width":1,".with_registry_action_minimum":1},
  "settings_registry.rs:detail_rows":{"table::registry_table_reserved_rows_with_budget":1,"table::registry_row_hit":1,"button::registry_action_width":1,".with_registry_action_minimum":1},
  "settings_layout.rs:detail_actions":{"detail_action_min":1,"popup::modal_grid_row":1,"button::action_with_min_width":1},
  "settings_layout.rs:detail_action_min":{"detail_action_min_at":1},
  "settings_layout.rs:detail_action_min_at":{"button::registry_action_width_at":1},
  "settings_layout.rs:editor_control_min":{"editor_control_widths":1},
  "settings_layout.rs:editor_control_widths":{"detail_action_min_at":1,".button_width_at":2},
  "settings_layout.rs:measured_editor_value_widths":{"editor_control_widths":1,"popup::measured_form_grid_geometry":1},
  "settings_layout.rs:transfer_form":{"popup::modal_section_stack":1},
  "settings_registry.rs:actions":{"table::registry_actions":1,"ui_layout::apply_spacing_role":1},
  "settings_registry.rs:measured_action_width":{"button::registry_action_width":1},
  "settings_registry.rs:action":{"button::action_with_min_width":1},
  "account_fields.rs:edit_registry_cell":{"table::registry_edit_cell":1},
  "table/mod.rs:registry_edit_cell":{"control_cell":1},
  "main.rs:source_section":{"card::reception_document_viewport":1},
  "main.rs:message_section":{"card::reception_document_viewport":1},
  "manual_workspace.rs:show":{"card::reception_document_viewport":1},
  "composite_reception.rs:reception_item_money_row":{"reception_item_row_inner":1},
  "composite_reception.rs:reception_freight_money_row_with_requirement":{"reception_item_row_inner":1},
  "composite_reception.rs:reception_item_row_inner":{
    "button::remove_at":1,"table::reception_item_value":1,"table::editable_cell_hit":3,"table::reception_item_row_layout":1
  },
  "model_group_manager.rs:show_editor":reviewedComposition({"popup::modal_flow_workspace":1,"popup::bounded_modal_window":1,".body_region":1,"table::registry_table":1},"modal"),
  "brand_manager.rs:show_editor":reviewedComposition({"popup::modal_flow_workspace":1,"popup::bounded_modal_window":1,".fixed_form_region":1},"modal"),
  "alias_manager.rs:show_editor":reviewedComposition({"popup::modal_flow_workspace":1,"popup::bounded_modal_window":1,".fixed_form_region":1},"modal"),
  "category_manager.rs:show_overlays":reviewedComposition({"popup::bounded_modal_window":1,"popup::modal_flow_workspace":1,".body_region":1, "ui_layout::fixed_result_viewport":1,"popup::show_delete_confirmation":1},"modal"),
  "order_history_manager.rs:show_memo_modal":reviewedComposition({"popup::bounded_modal_window":1,"popup::modal_flow_workspace":1,".fixed_form_region":1},"modal"),
  "main.rs:show_vat_settings":reviewedComposition({
    "popup::bounded_modal_window":1,"popup::modal_editor_workspace":1,".body_region":1,".footer":1,
    "table::registry_table_reserved_rows_with_budget":1,"table::registry_summary_footer":1
  },"modal"),
  "main.rs:show_edit_history":reviewedComposition({"popup::bounded_modal_window":1,"popup::modal_flow_workspace":1,".fixed_form_region":1},"modal"),
  "notification_center.rs:show":reviewedComposition({"popup::bounded_modal_window":1,"popup::modal_flow_workspace":1,".header_with_status_actions":1,".toolbar_list_region":1},"modal"),
  "composite_workflow.rs:workflow_header":{"button::disclosure_preview_at":1,"workflow_menu":1,"workflow_title_fit":1},
  "order_history_manager.rs:draw_line":{"button::disclosure_at":1,"table::history_data_text":6,"table::history_center_text":2,"table::history_data_tooltip":5,"table::history_amount_cell":1,"table::history_disclosure_geometry":1,"table::history_detail_geometry":1,"table::history_detail_product_text":1,"table::history_order_action_cell":1,"table::history_shipment_action_cell":1},
  "composite_workflow.rs:workflow_shipment_row":{"highlight::paint_parts":1,"workflow_product_parts":1,"card::paint_workflow_band_divider":1,"shipment_row_fill":1},
  "composite_workflow.rs:workflow_details":{".apply_shared_width":1,"ui_layout::apply_spacing_role":2},
  "composite_workflow.rs:workflow_shipment_hit":{".interact":1,"workflow_shipment_hover":1},
  // Check the owners as well, so a hollow wrapper cannot satisfy the gate.
  "card/mod.rs:reception_document_viewport":{
    "paint_source_document_surface":1,"reception_document_inner_rect":1,
    ".intersect":1,".restrict_shared_clip":1,"scroll_area":1,".auto_shrink":1
  },
  "button/mod.rs:remove_at":{"remove_at_response":1},
  "button/mod.rs:remove_at_response":{".interact":1,"paint_button_hover":1,".line_segment":1},
  "button/mod.rs:disclosure_at":{
    "paint_management_chevron":1,".interact":1,"ui_primitives::overflow_tooltip":1,"paint_button_hover":1
  },
  "button/mod.rs:disclosure_preview_at":{
    "paint_management_chevron":1,".interact":1,"ui_primitives::overflow_tooltip":1
  },
  "table/mod.rs:paint_editable_cell_text":{
    ".layout_no_wrap":1,"reception_item_value_origin":1,".with_shared_clip":1,".galley":1
  },
  "table/mod.rs:editable_cell_hit":{
    ".interact":1,"ui_primitives::overflow_tooltip":1,".on_hover_cursor":1
  },
};
// Keep existing routing for all unrelated composite contracts.
const registryCompositionScopes=new Set(Object.keys(compositeContracts).filter(scope=>
  (scope.startsWith("settings_view.rs:show_")&&!["settings_view.rs:show_account_transfer","settings_view.rs:show_page","settings_view.rs:show_basic","settings_view.rs:show_sender_modal","settings_view.rs:show_dispatch_modal","settings_view.rs:show_business_modal","settings_view.rs:show_channel_modal","settings_view.rs:show_price_tiers"].includes(scope))||scope.startsWith("settings_registry.rs:")||
  scope==="settings_view.rs:sender_registry_rows"||scope==="account_fields.rs:edit_registry_cell"||scope==="table/mod.rs:registry_edit_cell"));
const dataCellScopes=new Set([
  "excel_manager.rs:management_items_table","excel_manager.rs:show_page",
  "daily_settlement_manager.rs:report_table","product_manager.rs:show_catalog_surface",
  "freight_manager.rs:show_groups","freight_manager.rs:show_rates","freight_manager.rs:show_history"
]);
const ownedCompositionScopes=new Set([...registryCompositionScopes,...dataCellScopes,
  ...Object.keys(compositeContracts).filter(scope=>compositeContracts[scope][compositionStrict]),
  "dropdown/mod.rs:management_input_suggestions","ui_layout.rs:fixed_row","ui_layout.rs:fixed_result_viewport",
  "scrollbar/mod.rs:fixed_result_viewport","scrollbar/mod.rs:fixed_native_viewport","scrollbar/mod.rs:fixed_form_viewport","popup/mod.rs:fixed_form_region","popup/mod.rs:bounded_modal_window","popup/mod.rs:toolbar_list_region","popup/mod.rs:toolbar_body_region","table/mod.rs:registry_table_reserved_rows_with_budget","popup/mod.rs:header_with_status_actions","ui_layout/geometry.rs:fixed_detached_row",
  "table/mod.rs:worksheet_money_text","table/mod.rs:worksheet_money_field",
  "table/mod.rs:product_variant_cell","table/mod.rs:worksheet_money_cell",
  "table/mod.rs:product_link_cell","table/mod.rs:export_history_action_cell",
  "settings_view.rs:show_sender_modal","settings_layout.rs:editor_sections",
  "settings_view.rs:show_dispatch_modal","settings_view.rs:show_business_modal","settings_view.rs:show_channel_modal","settings_view.rs:show_price_tiers",
  "ui_layout.rs:management_toolbar_slot","ui_layout.rs:freight_assignment_toolbar_slot","ui_layout.rs:toolbar_slot",
  "table/mod.rs:freight_selector_cell","table/mod.rs:freight_settings_cell","freight_manager.rs:freight_history_table",
  ...Object.keys(compositeContracts).filter(scope=>scope.startsWith("workflow_board_ui.rs:")||
    scope.startsWith("composite_workflow.rs:")),
  ...Object.keys(compositeContracts).filter(scope=>scope.startsWith("order_history_manager.rs:")||
    scope.startsWith("table/mod.rs:history_")||scope.startsWith("table/mod.rs:reception_item")||
    scope==="table/mod.rs:paint_editable_cell_text"||[
      "composite_reception.rs:reception_item_row_inner",
      "composite_reception.rs:reception_item_money_row",
      "composite_reception.rs:reception_freight_money_row_with_requirement"
    ].includes(scope)),
  "table/mod.rs:management_data_cell","table/mod.rs:management_status_cell",
  "table/mod.rs:management_shortened_data_cell","table/mod.rs:management_category_cell","table/mod.rs:management_membership_cell",
  "address_search_popup.rs:show","address_search_popup.rs:detail_controls",
  "settings_view.rs:address_search_field_with_required","settings_view.rs:postcode_search_field",
  "settings_view.rs:show_account_transfer","settings_view.rs:show_page","settings_view.rs:show_basic",
  ...Object.keys(compositeContracts).filter(scope=>scope.startsWith("settings_layout.rs:")||
    ["ui_layout.rs:fixed_row_with_deferred_trailing","ui_layout.rs:management_scroll_page"].includes(scope))]);
const registryActionRoles={
  "settings_view.rs:show_dispatch_locations":"Dispatch",
  "settings_catalog.rs:show_catalog_registry":"Catalog",
  "settings_view.rs:show_channel_registry":"Channel",
  "settings_view.rs:show_sender_registry":"Sender",
  "settings_view.rs:sender_registry_rows":"Sender",
  "settings_view.rs:show_accounts":"Account",
  "settings_view.rs:show_account_rows":"Account",
};
const registryScreenRawBans=[".spacing_mut",".style_mut",".visuals_mut",".add_space",".shrink2",
  ".apply_shared_width",".with_layout",".horizontal",".scope_builder",".new_child",
  "card::measured_management_section_card","card::section_frame","ui_layout::fixed_row",
  "ui_primitives::section_divider","settings_help::card_heading","table::registry_table",
  "table::registry_table_min_rows","table::registry_table_reserved_rows","table::registry_table_reserved_rows_with_budget","table::registry_actions",
  "table::registry_row_hit",
  "table::control_cell","table::registry_edit_cell","button::action","button::action_with_min_width",
  "account_fields::edit","account_fields::edit_form",
  ".with_registry_action_minimum","button::registry_action_width",".restrict_shared_clip",".set_clip_rect",".with_shared_clip",".set_width",".set_min_width",".set_max_width"];
const fixedFormScopes=new Set(["settings_view.rs:show_business_modal","settings_view.rs:show_channel_modal",
  "settings_view.rs:show_dispatch_modal","settings_view.rs:show_sender_modal","settings_layout.rs:transfer_dialog"]);
const fixedFormRawBans=["popup::modal_window","popup::modal_editor_workspace",".frame",".body_region",".scroll_region","scrollbar::fixed_form_viewport","scrollbar::scroll_area",
  "scrollbar::apply_management_scroll_role","theme::scroll_rail_geometry",".set_clip_rect",".restrict_shared_clip",
  ".set_width",".set_min_width",".set_max_width"];
const compositeRawBans = {
  "freight_manager.rs:show_amount_delete_confirmation":["popup::show_decision_window","popup::decision_workspace","button::action",".actions",".header",".add_space",".spacing_mut"],
  "dropdown/mod.rs:management_input_suggestions":["ui_layout::fixed_result_viewport"],
  "product_manager.rs:show_catalog_surface":["input::money_field_with_unit","product_price_text","table::control_cell","table::money_editor_rects"],
  "excel_manager.rs:show_page":["table::control_cell"],
  "settings_view.rs:show_sender_modal":["table::paint_management_text_cell","ui_layout::fixed_row",...fixedFormRawBans],
  ...Object.fromEntries([...fixedFormScopes].filter(scope=>scope!=="settings_view.rs:show_sender_modal")
    .map(scope=>[scope,[...fixedFormRawBans,"ui_layout::fixed_result_viewport","scrollbar::fixed_result_viewport"]])),
  "freight_manager.rs:freight_history_table":[".text"],
  "composite_workflow.rs:workflow_action_line":[".galley",".layout_no_wrap","composite_workflow::workflow_compact_money"],
  "order_history_manager.rs:draw_line":["table::control_cell",".scope_builder",".restrict_shared_clip",".interact","button::paint_button_hover","ui_primitives::paint_management_chevron","table::paint_table_galley","typography::management_table_cell_galley","typography::management_table_cell_galley_with_state","typography::client_table_metadata_galley",".galley"],
  "freight_manager.rs:show_groups":["typography::fit_category_path",".galley","group_product_preview",".scope_builder",".restrict_shared_clip",".apply_shared_width"],
  "freight_manager.rs:show_rates":["typography::fit_category_path",".galley","group_product_preview",".text"],
  "freight_manager.rs:show_history":["typography::fit_category_path",".galley","group_product_preview"],
  "settings_view.rs:show_account_transfer":[".spacing_mut",".style_mut",".add_space",".new_child",".scope_builder",".restrict_shared_clip",".apply_shared_width",".with_layout",".horizontal","ui_layout::fixed_row","ui_layout::fixed_result_viewport","ui_layout::fixed_result_viewport_with_stable_rail","popup::modal_body_pair_with_gap","popup::modal_editor_workspace","ui_primitives::section_divider_symmetric",".on_hover_text","theme::role_surface_frame"],
  "settings_view.rs:show_basic":[".spacing_mut",".add_space",".horizontal",".with_layout","scrollbar::scroll_area","button::action"],
  ...Object.fromEntries([...registryCompositionScopes].filter(scope=>scope.startsWith("settings_view.rs:"))
    .map(scope=>[scope,registryScreenRawBans])),
  "composite_reception.rs:reception_item_row_inner":[
    ".interact",".line_segment",".layout_no_wrap",".galley",".on_hover_cursor","ui_primitives::overflow_tooltip",
    ".shrink2","table::reception_item_columns","table::reception_item_text_clip","table::paint_editable_cell_text"
  ],

  "composite_workflow.rs:workflow_header":[".interact","button::paint_button_hover"],
  "composite_workflow.rs:workflow_shipment_row":[".rect_stroke"],
  "workflow_board_ui.rs:group_frame":[".interact","table::inline","composite_workflow::workflow_shipment_hover"],
  "workflow_board_ui.rs:pending_frame":[".interact","table::inline","composite_workflow::workflow_shipment_hover"],
  "main.rs:message_section":["scroll_area","scrollbar::scroll_area",".set_clip_rect",".restrict_shared_clip",".scope_builder"]
};

// The approved control roles must receive the full owner-produced geometry.
const ownedRoleEntries={
  product_variant_cell:{owner:"table",scope:"product_manager.rs:show_catalog_surface",args:{2:"cells [ 1 ]",3:"row_clip"},prefix:5},
  worksheet_money_cell:{owner:"table",scope:"product_manager.rs:show_catalog_surface",args:{2:"cells [ offset + 2 ]",3:"row_clip"},prefix:5},
  product_link_cell:{owner:"table",scope:"product_manager.rs:show_catalog_surface",args:{2:"cells [ action_column ]",3:"row_clip"},prefix:5},
  export_history_action_cell:{owner:"table",scope:"excel_manager.rs:show_page",args:{2:"cells [ 3 ]"},prefix:3},
  history_order_action_cell:{owner:"table",scope:"order_history_manager.rs:draw_line",args:{2:"columns [ 6 ]",3:"area"},prefix:4},
  history_shipment_action_cell:{owner:"table",scope:"order_history_manager.rs:draw_line",args:{2:"& geometry",3:"area"},prefix:4},
  freight_assignment_toolbar_slot:{owner:"ui_layout",scope:"freight_manager.rs:show_groups",args:{1:"toolbar_rect"},prefix:4},
  sender_location_row:{owner:"settings_layout",scope:"settings_view.rs:show_sender_modal"},
  workflow_compact_rows:{owner:"composite_workflow"},
  workflow_header:{owner:"composite_workflow",scopes:["workflow_board_ui.rs:group_frame","workflow_board_ui.rs:pending_frame"],args:{1:"top"},prefix:2},
  workflow_action_line:{owner:"composite_workflow",scopes:["workflow_board_ui.rs:group_frame","workflow_board_ui.rs:pending_frame"],args:{1:"bottom"},prefix:2},
  compact_card_height:{owner:"composite_workflow"},
};
const roleOwnerFiles={table:"table/mod.rs",ui_layout:"ui_layout.rs",settings_layout:"settings_layout.rs",composite_workflow:"composite_workflow.rs",popup:"popup/mod.rs",checkbox:"checkbox/mod.rs"};
function testOnlyUiFile(file){
  return /(?:^|\/)(?:tests|regression_tests|ui_regressions|ui_test_support|test_workspace_init|[^/]+_tests)\.rs$/.test(file);
}
function roleEntry(v,i){
  return Object.hasOwn(ownedRoleEntries,v[i])?ownedRoleEntries[v[i]]:null;
}
export function auditComposite(source,file,requireCalls=false,review=null,context=null,before=null){
  const parsed=compositionParse(source,context?.tokens),{tokens,v,pairs,scopes}=parsed;
  const hits=[],seen=new Map(),toolbarParts=new Set();
  const flag=(i,rule)=>hits.push({line:tokens[i]?.line||1,rule});
  const match=(i,name)=>{
    if(name.startsWith("."))return v[i]==="."&&v[i+1]===name.slice(1)&&callOpen(v,pairs,i+2)>=0;
    if(name.includes("::")){
      const [owner,call]=name.split("::");
      return v[i]===owner&&v[i+1]==="::"&&v[i+2]===call&&callOpen(v,pairs,i+3)>=0;
    }
    return v[i]===name&&callOpen(v,pairs,i+1)>=0&&!["fn",".","::"].includes(v[i-1]);
  };
  for(let i=0;i<v.length;i++){
    const scope=file+":"+scopes[i];
    const open=callOpen(v,pairs,i+3);
    if(file==="address_search_popup.rs"&&[".spacing_mut",".add_space",".with_layout",".shared_allocate_exact_size",".painter",".interact","ui_layout::fixed_row","ui_layout::fixed_status_slot","button::action_with_min_width","table::paint_management_table_row_rule"].some(name=>match(i,name)))
      flag(i,"address search layout must use the shared search roles: "+scope);
    if(dataCellScopes.has(scope)&&v[i]==="table"&&v[i+1]==="::"&&
      ["management_data_cell","management_status_cell","management_shortened_data_cell","management_category_cell","management_membership_cell"].includes(v[i+2])&&open>=0){
      const [row,cell]=callPrefix(v,pairs,open,2).args;
      const completeCell=row==="row"&&(scope==="daily_settlement_manager.rs:report_table"
        ? cell==="* cell"
        : scope==="freight_manager.rs:show_history"
          ? /^cells \[ (?:[0-9]+|column) \]$/.test(cell??"")
          : /^cells \[ (?:[0-9]+|offset \+ 2|action_column) \]$/.test(cell??""));
      if(!completeCell)flag(i,"management data cell must receive the complete column rectangle: "+scope);
    }
    // A new settings editor must declare its reviewed body role rather than
    // silently reusing the old generic viewport. Existing list/viewer roles
    // outside settings are not reclassified by this rule.
    if(file==="settings_view.rs"&&!fixedFormScopes.has(scope)
      &&["fixed_form_editor_window","modal_editor_workspace","modal_flow_workspace","modal_flow_workspace_measured"].some(name=>match(i,"popup::"+name)))
      flag(i,"new settings modal requires an explicit reviewed body role: "+scope);
    if(v[i]==="fixed_form_viewport"&&!["scrollbar/mod.rs","popup/mod.rs"].includes(file)&&!testOnlyUiFile(file))
      flag(i,"fixed form viewport must be called through its popup owner: "+scope);
    if(fixedFormScopes.has(scope)){
      if(v[i]==="."&&v[i+1]==="fixed_form_region"&&v[i-1]!=="workspace")
        flag(i,"fixed form must be owned by the popup workspace: "+scope);
      if(scope==="settings_view.rs:show_sender_modal"&&match(i,"ui_layout::fixed_result_viewport")
        &&callPrefix(v,pairs,open,1).args[0]!=="ui")
        flag(i,"sender nested list cannot replace the outer fixed form: "+scope);
    }
    if(v[i]==="registry_detail_row"&&!testOnlyUiFile(file))
      flag(i,"retired detail chevron renderer; use the shared whole-row target");
    if(scope==="settings_registry.rs:detail_rows"&&match(i,"ui_primitives::paint_management_chevron_with_color"))
      flag(i,"detail registries must not draw a separate chevron");
    const detailHeadings={
      "settings_view.rs:show_dispatch_locations":'["입출고지 명칭","주소","출고 처리 방식","상품 인계 방식"]',
      "settings_catalog.rs:show_catalog_registry":'["상품군 이름"]',
      "settings_view.rs:sender_registry_rows":'["송하인","주소","연락처","상태"]',
      "settings_view.rs:show_channel_registry":'["판매 경로 명칭","주문을 받는 곳","거래 형태","기본 출고지",""]',
    };
    if(detailHeadings[scope]&&match(i,"settings_registry::detail_rows")){
      const code=tokens.map(t=>t.literal??t.v);
      if(contractCount(code,detailHeadings[scope])!==1)
        flag(i,"detail registry must contain exactly its data headings: "+scope);
    }
    if(match(i,"settings_layout::detail_actions")&&!["settings_view.rs:show_dispatch_modal","settings_view.rs:draw","freight_manager.rs:show_amount_tariff_editor"].includes(scope))
      flag(i,"detail actions must be owned by the reviewed editor composition");
    // Settings page dimensions belong to the two page roles only.
    if(v[i]==="registry_table_capped_rows")flag(i,"retired content-shrinking settings registry viewport");
    if(/^SETTINGS_.*CARD_MAX_WIDTH$/.test(v[i]))flag(i,"retired tab-specific settings card width");
    if(["SETTINGS_FORM_MAX_WIDTH","SETTINGS_REGISTRY_MAX_WIDTH"].includes(v[i])&&
      file!=="theme.rs"&&scope!=="settings_layout.rs:page_width")
      flag(i,"settings width token outside shared page role: "+scope);
    if(file==="settings_view.rs"&&["show_basic_body","show_files","show_system","show_work_settings"].includes(scopes[i])&&
      (match(i,".apply_shared_width")||match(i,".set_width")||match(i,".set_max_width")||match(i,".set_min_width")))
      flag(i,"settings form width belongs to shared page/card owner: "+scope);
    if(scope==="settings_registry.rs:show"&&match(i,".apply_shared_width"))
      flag(i,"registry width belongs to shared page role");
    if(file==="settings_registry.rs"&&(match(i,"table::registry_table_reserved_rows")||match(i,"table::registry_table_reserved_rows_with_budget"))){
      const bounded=match(i,"table::registry_table_reserved_rows_with_budget");
      const args=callPrefix(v,pairs,open,7).args;
      if(args[4]!=="VISIBLE_ROWS"||args[bounded?6:5]!=="count"||(bounded&&args[5]!=="body_budget"))
        flag(i,"registry viewport must reserve ten rows independently of real row count");
    }
    if(file==="settings_view.rs"&&match(i,"card::measured_management_section_card"))
      flag(i,"settings card frame must use shared card_surface");
    if(file==="settings_view.rs"&&["show_basic_body","show_work_settings","show_files","show_system","show_legacy_sender_review"].includes(scopes[i])&&match(i,".add_space"))
      flag(i,"settings card gap must use CardStack");
    const registryRole=registryActionRoles[scope];
    if(registryRole&&v[i]==="settings_registry"&&v[i+1]==="::"&&open>=0){
      const call=v[i+2];
      if(call==="rows"||call==="detail_rows"||call==="show"){
        const args=callPrefix(v,pairs,open,2).args;
        if(args[1]!=="settings_registry :: Role :: "+registryRole)
          flag(i,"registry action reservation must use its owning role: "+scope);
      }
      if(registryRole!=="Account"&&["rows","actions"].includes(call))
        flag(i,"detail list cannot use the legacy row-button path: "+scope);
      if(call==="actions"&&callPrefix(v,pairs,open,2).args[1]!=="action_row")
        flag(i,"registry actions must consume the opaque row token: "+scope);
    }
    if(registryRole&&v[i]==="actions"&&v[i+1]==="."&&["standard","danger","action"].includes(v[i+2]))
      flag(i,"registry actions must use the closed action roles: "+scope);
    const role=roleEntry(v,i);
    if(role&&!testOnlyUiFile(file)&&file!==roleOwnerFiles[role.owner]){
      const roleOpen=callOpen(v,pairs,i+1);
      if(v[i-2]!==role.owner||v[i-1]!=="::"||roleOpen<0){
        flag(i,"owned role requires direct "+role.owner+"::"+v[i]+" call; no imported or aliased entry");
      }else if((scope===role.scope||role.scopes?.includes(scope))&&role.args){
        const args=callPrefix(v,pairs,roleOpen,role.prefix).args;
        for(const [index,want] of Object.entries(role.args))
          if(args[index]!==want)flag(i,"owned role must receive full geometry: "+scope+" "+v[i]+" argument "+index);
        if(v[i]==="freight_assignment_toolbar_slot"){
          const part=args[2];
          if(!["crate :: ui_layout :: ToolbarPart :: Search","crate :: ui_layout :: ToolbarPart :: Actions"].includes(part)||
            toolbarParts.has(part))flag(i,"freight toolbar requires distinct Search and Actions roles");
          else toolbarParts.add(part);
        }
      }
    }
    for(const name of Object.keys(compositeContracts[scope]||{})){
      if(match(i,name)){
        const key=scope+":"+name;
        const count=(seen.get(key)||0)+1;seen.set(key,count);
        // Screen-level consumers may repeat a valid shared control freely.
        // Retain exact cardinality only inside shared component owners.
        if(ownedCompositionScopes.has(scope)&&count>compositeContracts[scope][name])
          flag(i,"unexpected registry composition call: "+key);
        else if(!["main.rs","manual_workspace.rs","model_group_manager.rs","brand_manager.rs","alias_manager.rs","workflow_board_ui.rs","order_history_manager.rs"].includes(file)&&count>compositeContracts[scope][name])
          if(review!==null)review.push({line:tokens[i].line,rule:"review composite call count: "+key});
          else flag(i,"unexpected composite call: "+key);
      }
    }
    for(const name of compositeRawBans[scope]||[]){
      if(match(i,name))flag(i,"raw composite renderer: "+scope+" "+name);
    }
    // Document geometry must never be exposed as a second screen API.
    if(v[i]==="source_document_frame")
      flag(i,"retired document frame; use card::reception_document_viewport");
    if(file!=="card/mod.rs"&&["paint_source_document_surface","reception_document_inner_rect"].includes(v[i]))
      flag(i,"document surface/geometry outside card owner: "+v[i]);
  }
  if(requireCalls||[...ownedCompositionScopes].some(scope=>scope.startsWith(file+":"))){
    for(const [scope,required] of Object.entries(compositeContracts)){
      if(!scope.startsWith(file+":")||(!requireCalls&&!ownedCompositionScopes.has(scope)))continue;
      for(const [name,min] of Object.entries(required)){
        const count=seen.get(scope+":"+name)||0;
        if(count<min)flag(0,"missing composite contract: "+scope+" requires "+name+" ("+count+"/"+min+")");
      }
    }
  }
  // Bounded native windows must use the same actual width for all three
  // constraints. List height must reserve the complete master toolbar.
  const boundedPatterns={
    "popup/mod.rs:bounded_modal_window":[
      ["let width=modal_bounded_content_width(area.width(),preferred);",1],
      ["modal_window(ctx,title,id,area).default_width(width).min_width(width).max_width(width)",1]
    ],
    "popup/mod.rs:toolbar_list_region":[
      ["self.toolbar_body_region(area_height,|host,height|crate::scrollbar::fixed_result_viewport(host,id,height,contents).1)",1]
    ],
    "popup/mod.rs:toolbar_body_region":[
      ["let height=modal_body_height_budget(area_height-(modal_master_header_with_toolbar_height()-theme::MODAL_HEADER_HEIGHT),false);",1],
      ["self.body_region(|host|contents(host,height))",1],
      ["scrollbar::fixed_result_viewport(",0]
    ],
    "table/mod.rs:registry_table_reserved_rows_with_budget":[
      ["return registry_table_reserved_rows(ui,id,labels,columns,reserved_rows,count,reveal,tone,draw);",1],
      ["let chrome=theme::MANAGEMENT_TABLE_HEADER_HEIGHT+if horizontal{rail}else{0.0};",1],
      ["let target=reserved_rows as f32*theme::MANAGEMENT_COMPACT_ROW_HEIGHT;",1],
      ["let height=target.min((budget-chrome).floor().max(1.0));",1],
      ["Vec2::new(width,chrome+height)",1],
      ["registry_table_inner(body,id,labels,columns,height,true,true,count,count,reveal,tone,draw)",1]
    ],
    "settings_view.rs:show_sender_registry":[
      ["self.sender_registry_rows(form,&rows,editable,&mut open,None)",1]
    ],
    "settings_view.rs:sender_registry_rows":[
      ["rows.len(),editable,body_budget,|row,cells,i,clicked,_|",1]
    ],
    "freight_manager.rs:show_amount_registry":[
      ["workspace.toolbar_body_region(area.height(),|body,body_budget|",1],
      ["10,Some(body_budget),records.len(),None,|_|crate::table::RowTone::SelectedIf(false)",1],
      [".toolbar_list_region(",0]
    ],
    "popup/mod.rs:header_with_status_actions":[
      ["self.header_with_toolbar(title,close_label,enabled,|toolbar|",1],
      ["toolbar.with_layout(Layout::right_to_left(Align::Center),|bar|",1],
      ["crate::button::action(bar,caption,theme::ButtonRole::Standard,*enabled).clicked()",1],
      ['status.filter(|value|!value.is_empty()).unwrap_or(" ")',1]
    ],
    "category_manager.rs:show_overlays":[
      ["crate::popup::bounded_modal_window(ctx,\"선택 분류 편집\",\"native-category-editor\",work_area,theme::MODAL_DECISION_MAX_WIDTH)",1],
      [".default_width(",0],[".min_width(",0],[".max_width(",0]
    ],
    "order_history_manager.rs:show_memo_modal":[
      ["crate::popup::bounded_modal_window(ctx,\"사용자 메모\",\"history-shipment-memo\",work_area,520.0)",1],
      [".default_width(",0],[".min_width(",0],[".max_width(",0]
    ],
    "main.rs:show_edit_history":[
      ["crate::popup::bounded_modal_window(ctx,\"최초 분석 및 수정 이력\",\"reception-correction-history\",work_area,860.0)",1],
      [".default_width(",0],[".min_width(",0],[".max_width(",0]
    ],
    "notification_center.rs:show":[
      ['crate::popup::bounded_modal_window(ctx,"알림","notification-center",area,theme::MODAL_DECISION_MAX_WIDTH)',1],
      ['workspace.toolbar_list_region("notification-center-list",area.height(),',1],
      ['workspace.header_with_status_actions("알림","닫기",true,self.error.as_deref(),',1],
      [".default_width(",0],[".min_width(",0],[".max_width(",0]
    ],
    "model_group_manager.rs:show_editor":[
      ['crate::popup::bounded_modal_window(ctx,title,"model-group-editor",rect,theme::MODAL_DEFAULT_MAX_WIDTH)',1],
      [".default_width(",0],[".min_width(",0],[".max_width(",0]
    ],
    "brand_manager.rs:show_editor":[
      ['crate::popup::bounded_modal_window(ctx,title,"brand-editor",work_area,theme::MODAL_DEFAULT_MAX_WIDTH)',1],
      [".default_width(",0],[".min_width(",0],[".max_width(",0]
    ],
    "alias_manager.rs:show_editor":[
      ['crate::popup::bounded_modal_window(ctx,title,"alias-editor",work_area,theme::MODAL_DEFAULT_MAX_WIDTH)',1],
      [".default_width(",0],[".min_width(",0],[".max_width(",0]
    ]
  };
  for(const [scope,patterns] of Object.entries(boundedPatterns)){
    if(!scope.startsWith(file+":"))continue;
    const fn=scope.slice(file.length+1);
    const body=tokens.filter((_,index)=>scopes[index]===fn).map(token=>token.literal??token.v);
    for(const [pattern,want] of patterns)
      if(contractCount(body,pattern)!==want)flag(0,"bounded popup composition: "+scope+" expected "+want+" of "+pattern);
  }
  // Existing toolbar roles own IDs, ordering, width policy and wrapping.
  // Only these migrated consumers are constrained; the lower level slot
  // remains available for the intentionally different management masters.
  const toolbarPatterns={
    "ui_layout.rs:management_toolbar_pair":[
      ['ToolbarRole::Client=>ToolbarPair{search_id:"client-master-search-toolbar",actions_id:"client-master-actions-toolbar",narrow_search_id:"client-master-search-narrow",narrow_actions_id:"client-master-actions-narrow",stack_width:theme::MANAGEMENT_CLIENT_TOOLBAR_STACK_WIDTH,search_max:f32::INFINITY,actions_width:theme::MANAGEMENT_TOOLBAR_ACTIONS_WIDTH,narrow_actions_first:false,actions_rtl:false,clip:true,}',1],
      ['ToolbarRole::Category=>ToolbarPair{search_id:"category-map-search-toolbar",actions_id:"category-map-actions-toolbar",narrow_search_id:"category-map-search-narrow",narrow_actions_id:"category-map-actions-narrow",stack_width:theme::CATALOG_MAP_TOOLBAR_STACK_WIDTH+focus_action_width,search_max:theme::CATALOG_SEARCH_WIDTH,actions_width:theme::CATALOG_MAP_TOOLBAR_ACTIONS_WIDTH+focus_action_width,narrow_actions_first:true,actions_rtl:true,clip:false,}',1],
      ['ToolbarRole::FilePath=>ToolbarPair{search_id:"settings-path",actions_id:"settings-path-actions",narrow_search_id:"settings-path-narrow",narrow_actions_id:"settings-path-actions-narrow",stack_width:theme::MANAGEMENT_EXCEL_TOOLBAR_ACTIONS_WIDTH+theme::MANAGEMENT_SEARCH_MIN_WIDTH+theme::SPACE_12,search_max:f32::INFINITY,actions_width:theme::MANAGEMENT_EXCEL_TOOLBAR_ACTIONS_WIDTH,narrow_actions_first:false,actions_rtl:true,clip:true,}',1],
      ['let focus_action_width=if matches!(role,ToolbarRole::Category){let standard=theme::ButtonRole::Standard;let primary=theme::ButtonRole::Primary;let action_width=crate::button::navigation_intrinsic_width(ui,"+ 하위 분류 추가",primary)+crate::button::navigation_intrinsic_width(ui,"선택 분류 편집",standard)+crate::checkbox::checkbox_inline_width(ui,"집중 탐색")+3.0*theme::SPACE_8;(action_width-theme::CATALOG_MAP_TOOLBAR_ACTIONS_WIDTH).max(theme::INPUT_HEIGHT*3.0+theme::SPACE_12+theme::SPACE_16)}else{0.0};',1],
      ["if matches!(role,ToolbarRole::FilePath)&&ui.available_width()<policy.actions_width{draw(ui,ToolbarPart::Search);ui.with_layout(Layout::right_to_left(Align::Center).with_main_wrap(true),|slot|draw(slot,ToolbarPart::Actions));return;}",1]
    ],
    "ui_layout.rs:management_status_line":[
      ["let ink=if has_error{theme::message_ink(theme::MessageInkRole::Danger)}else{theme::text_ink(theme::TextRole::Metadata,theme::TextState::Normal)};",1],
      ["fixed_status_slot(ui,ui.available_width(),typography::METADATA_LINE_HEIGHT,display,tooltip,ink)",1]
    ],
    "client_manager.rs:show_page":[["crate::ui_layout::management_toolbar_pair(section,crate::ui_layout::ToolbarRole::Client,|slot,part|match part{crate::ui_layout::ToolbarPart::Search=>self.list_search(slot,Arc::clone(&gateway)),crate::ui_layout::ToolbarPart::Actions=>self.list_toolbar_actions(slot,Arc::clone(&gateway)),})",1]],
    "category_manager.rs:show_page":[["crate::ui_layout::management_toolbar_pair(panel,crate::ui_layout::ToolbarRole::Category,",1]],
    "settings_view.rs:show_files":[["crate::ui_layout::management_toolbar_pair(area,crate::ui_layout::ToolbarRole::FilePath,",1]],
    "client_manager.rs:search_tag_editor":[["crate::ui_layout::management_status_line(panel,notice,notice,false)",1],["ui_layout::fixed_status_slot(",0]],
    "category_manager.rs:show_overlays":[["crate::ui_layout::management_status_line(body,legacy_notice,legacy_notice,false)",1],["ui_layout::fixed_status_slot(",0]],
    "model_group_manager.rs:show_editor":[["crate::ui_layout::management_status_line(heading,guidance.as_deref(),guidance.as_deref(),false)",1],["ui_layout::fixed_status_slot(",0]],
    "order_history_manager.rs:show_memo_modal":[["crate::ui_layout::management_status_line(ui,status,status,self.memo_error.is_some())",1],["ui_layout::fixed_status_slot(",0]],
    "daily_settlement_manager.rs:settlement_date_toolbar":[['crate::ui_layout::management_status_line(ui,Some("결산 날짜는 YYYY-MM-DD 형식으로 입력하세요."),None,true)',1],["ui_layout::fixed_status_slot(",0]]
  };
  for(const [scope,patterns] of Object.entries(toolbarPatterns)){
    if(!scope.startsWith(file+":"))continue;
    const fn=scope.slice(file.length+1);
    const body=tokens.filter((_,index)=>scopes[index]===fn).map(token=>token.literal??token.v);
    for(const [pattern,want] of patterns)
      if(contractCount(body,pattern)!==want)flag(0,"management toolbar role: "+scope+" expected "+want+" of "+pattern);
  }
  if(file!=="ui_layout.rs"&&v.includes("ToolbarPair"))
    flag(v.indexOf("ToolbarPair"),"management toolbar role: raw policy is private");
  const recordPatterns={
    "card/mod.rs:record_heading":[
      ["ui.add(egui::Label::new(typography::subsection_heading(title)).wrap());if !metadata.is_empty(){ui.add(egui::Label::new(typography::caption(metadata)).wrap());}",1]
    ],
    "card/mod.rs:review_message":[
      ["ui.add(egui::Label::new(typography::review_title(title,tone)).wrap());for detail in details{review_detail_line(ui,tone,detail);}",1]
    ],
    "card/mod.rs:review_detail_line":[
      ["ui.add(egui::Label::new(typography::review_detail(detail,tone)).wrap());",1]
    ],
    "order_history_detail.rs:shipment_entry":[["crate::card::record_heading(card,&title,&metadata)",1],["typography::subsection_heading(",0]],
    "order_history_detail.rs:audit_panel":[["for change in changes{crate::card::record_heading(ui,&change.title,&kst(&change.at));",1],["typography::subsection_heading(",0]],
    "notification_center.rs:show":[
      ['crate::card::record_heading(card,text("title"),text("at"))',1],
      ['card.horizontal(|row|{row.with_layout(egui::Layout::right_to_left(egui::Align::Center).with_main_wrap(true),|bar|',1],
      ['typography::field_label(text("title"))',0],
      ['crate::card::record_heading(card,text("title"),text("at"));card.horizontal(|row|{row.with_layout(',1]
    ],
    "review_panel.rs:issue_card":[["card::review_message(",7],["card::review_detail_line(",13],["typography::review_title(",0],["typography::review_detail(",0]],
    "review_panel.rs:address_advisory_card":[["card::review_address_lead(",1],["card::review_detail_line(",3],["card::review_address_candidate_heading(",1],["card::review_address_candidate(",1],["card::review_address_shared_lot(",1],["typography::review_title(",0],["typography::review_detail(",0]],
    "review_panel.rs:show_with_client_actions":[["card::review_message(",3],["card::review_detail_line(",4],["typography::review_title(",1],["typography::review_detail(",0]]
  };
  for(const [scope,patterns] of Object.entries(recordPatterns)){
    if(!scope.startsWith(file+":"))continue;
    const fn=scope.slice(file.length+1);
    const body=tokens.filter((_,index)=>scopes[index]===fn).map(token=>token.literal??token.v);
    for(const [pattern,want] of patterns)
      if(contractCount(body,pattern)!==want)flag(0,"record information hierarchy: "+scope+" expected "+want+" of "+pattern);
  }
  // Actual native interaction must consume the painted row without a local
  // rectangle substitute. Reception preview is intentionally paint-only.
  const workflowPatterns={
    "composite_workflow.rs:workflow_shipment_hit":[
      ["let response=ui.interact(row.rect,id,Sense::click());",1],
      ["if hover_enabled{workflow_shipment_hover(ui,&response,chosen,previewed);}",1],
      ['Id::new(("workflow-shipment",shipment_id,in_preview))',1],
      ['Id::new(("pending-reception-row",draft_id,index,in_preview))',1]
    ],
    "composite_workflow.rs:workflow_shipment_row":[["let fill=shipment_row_fill(chosen,previewed);",1]],
    "composite_workflow.rs:workflow_details":[["body(details)",1]],
    "workflow_board_ui.rs:group_frame":[["ui,&label,WorkflowShipmentTarget::Confirmed{shipment_id:ship.id.as_str(),in_preview},open||in_preview,chosen,previewed",1],
      ["if (open||in_preview)&&response.clicked(){event=Some(Event::SelectShipment(Selection{",1]],
    "workflow_board_ui.rs:pending_frame":[
      ["ui,&response,WorkflowShipmentTarget::Pending{draft_id:draft.id.as_str(),index:0usize,in_preview},open,false,false",1],
      ["ui,&response,WorkflowShipmentTarget::Pending{draft_id:draft.id.as_str(),index,in_preview},open,chosen,previewed",1],
      ["if open&&action.clicked(){event=Some(Event::SelectPending(draft.id.clone()));}",1],
      ["if open&&action.clicked(){event=Some(Event::SelectPendingRecipient(PendingTarget::recipient(&draft.id,recipient_id)));}",1]
    ],
    "main.rs:details_and_freight":[
      ["let cells=crate::composite_reception::reception_item_money_row(",3],
      ["crate::composite_reception::reception_freight_row_controls(",1],
      ["crate::composite_reception::reception_freight_money_row(",3],
      ["crate::composite_reception::reception_freight_money_row_with_requirement(",1],
      ["freight_actions.amount_rect",1],["freight_actions.amount_clicked",1]
    ],
    "manual_workspace.rs:show":[
      ["let cells=crate::composite_reception::reception_item_money_row(",1],
      ["let hit=crate::composite_reception::reception_freight_money_row(",1],
      ["if hit.clicked()",1],["items_ui,hit.rect,hit.rect,false,busy",1],
      ["cells.remove_clicked",1]
    ]
  };
  for(const [scope,patterns] of Object.entries(workflowPatterns)){
    if(!scope.startsWith(file+":"))continue;
    const fn=scope.slice(file.length+1);
    const body=tokens.filter((_,index)=>scopes[index]===fn).map(token=>token.literal??token.v);
    for(const [pattern,want] of patterns)
      if(contractCount(body,pattern)!==want)flag(0,"workflow native geometry: "+scope+" expected "+want+" of "+pattern);
  }
  const hasStrict=Object.keys(compositeContracts).some(s=>s.startsWith(file+":")&&compositeContracts[s][compositionStrict]);
  if(hasStrict||before!==null&&source!==before){
    const current=compositionIndex(file,parsed);
    const previous=before!==null&&source!==before?compositionIndex(file,compositionParse(before)):null;
    hits.push(...compositionAdmission(file,current,previous));
  }
  return hits;
}
const receptionItemRowFixture="fn reception_item_row_inner(){table::reception_item_row_layout();button::remove_at();table::reception_item_value();table::editable_cell_hit();table::editable_cell_hit();table::editable_cell_hit();} fn reception_item_money_row(){reception_item_row_inner();} fn reception_freight_money_row_with_requirement(){reception_item_row_inner();}";
function compositeSelfTest(){
  const file="composite_reception.rs";
  const good=receptionItemRowFixture;
  assert.equal(auditComposite(good,file,true).length,0);
  const disconnected=good.replace("fn reception_item_money_row(){reception_item_row_inner();}", "fn reception_item_money_row(){}");
  assert.ok(auditComposite(disconnected,file).some(hit=>hit.rule.includes("reception_item_money_row requires reception_item_row_inner")));
  assert.equal(auditComposite(good.replace("button::remove_at();","ui.interact(r,id,sense);"),file,true).length,2);
  assert.equal(auditComposite(good.replace("table::editable_cell_hit();","fake::editable_cell_hit();"),file,true).length,1);
  assert.equal(auditComposite(good.replace("table::editable_cell_hit();","table::editable_cell_hit();table::editable_cell_hit();"),file,true).length,1);
  assert.equal(auditComposite(good.replace("button::remove_at();","")+" fn unrelated(){button::remove_at();}",file,true).length,1);
  assert.equal(auditComposite(good+" #[cfg(test)] mod tests{fn reception_item_row_with_vat(){ui.interact(r,id,sense);}}",file,true).length,0);
  assert.equal(auditComposite("fn render(){card::source_document_frame();}","new_screen.rs").length,1);
  assert.equal(auditComposite("fn render(){card::paint_source_document_surface(ui,r);}","new_screen.rs").length,1);
  assert.equal(auditComposite("fn render(){card::reception_document_viewport(ui,r,a,b,f);}","new_screen.rs").length,0);
  assert.equal(auditComposite("fn render(){/* card::source_document_frame(); */ let s=\"source_document_frame\";}","new_screen.rs").length,0);
  // This fixture intentionally supplies a complete reviewed history scope
  // alongside the unrelated message/source snippets. Production admission
  // must still reject removal of the whole registered history function.
  const historyFixture='fn show_edit_history(){crate::popup::bounded_modal_window(ctx,"최초 분석 및 수정 이력","reception-correction-history",work_area,860.0).show(ctx,|ui|{crate::popup::modal_flow_workspace(ui,|workspace|{workspace.fixed_form_region(id,height,draw);});});}';
  const vatFixture='fn show_vat_settings(){popup::bounded_modal_window(ctx);popup::modal_editor_workspace(modal,title,close,true,|workspace|{workspace.body_region(|ui|{table::registry_table_reserved_rows_with_budget(ui);table::registry_summary_footer(ui,detail,labels,total);});workspace.footer(a,b);});}';
  const mainHits=source=>auditComposite(source,"main.rs").filter(hit=>!hit.rule.startsWith("workflow native geometry: main.rs:details_and_freight "));
  assert.ok(mainHits("fn message_section(){}").some(hit=>hit.rule==="composition admission main.rs:show_edit_history: registered function missing"));
  assert.deepEqual(mainHits(historyFixture+" "+vatFixture),[]);
  assert.ok(mainHits(historyFixture+" "+vatFixture.replace(".body_region(",".fixed_form_region("))
    .some(hit=>hit.rule.includes("composition admission main.rs:show_vat_settings:")));
  assert.ok(mainHits(historyFixture).some(hit=>hit.rule==="composition admission main.rs:show_vat_settings: registered function missing"));
  assert.ok(mainHits(historyFixture.replace("workspace.fixed_form_region(id,height,draw);","")).some(hit=>hit.rule.includes("composition admission main.rs:show_edit_history:")));
  const messageHits=source=>mainHits(historyFixture+" "+vatFixture+" "+source);
  assert.equal(messageHits("fn message_section(){ui.scope_builder(a,b);}").length,1);
  assert.equal(messageHits("fn source_section(){ui.scope_builder(a,b);}").length,0);
  // These are extensions of the existing ownership self-test, not a
  // separate validation job. A nested function must not steal its parent.
  assert.equal(auditComposite(good.replace("button::remove_at();","fn local(){} button::remove_at();"),file,true).length,0);
  assert.equal(auditComposite(good.replace("button::remove_at();","fn local(){button::remove_at();}"),file,true).length,1);
  assert.equal(messageHits("fn unrelated(){fn local(){}} fn message_section(){fn helper(){} ui.scope_builder(a,b);}").length,1);
  const roleSource="fn show_catalog_surface(){table::product_variant_cell(row,id,cells[1],row_clip,true,|ui,w|{});}";
  const ownershipHits=source=>auditComposite(source,"product_manager.rs").filter(hit=>hit.rule.startsWith("owned role"));
  assert.equal(ownershipHits(roleSource).length,0);
  assert.equal(ownershipHits(roleSource.replace("product_variant_cell(","product_variant_cell::<R>(")).length,0);
  assert.equal(ownershipHits(roleSource.replace("cells[1]","cells[1].shrink2(inset)")).length,1);
  assert.equal(ownershipHits(roleSource.replace("row_clip","row_clip.intersect(other)")).length,1);
  assert.equal(ownershipHits(roleSource.replace("table::product_variant_cell","t::product_variant_cell")).length,1);
  assert.equal(ownershipHits("use crate::table::{product_variant_cell as slot}; "+roleSource).length,1);
  const toolbarSource="fn show_groups(){ui_layout::freight_assignment_toolbar_slot(ui,toolbar_rect,crate::ui_layout::ToolbarPart::Search,true,|ui|{});ui_layout::freight_assignment_toolbar_slot(ui,toolbar_rect,crate::ui_layout::ToolbarPart::Actions,true,|ui|{});}";
  const toolbarHits=source=>auditComposite(source,"freight_manager.rs").filter(hit=>hit.rule.startsWith("owned role")||hit.rule.startsWith("freight toolbar"));
  assert.equal(toolbarHits(toolbarSource).length,0);
  assert.equal(toolbarHits(toolbarSource.replace("ToolbarPart::Actions","ToolbarPart::Search")).length,1);
  assert.equal(toolbarHits(toolbarSource.replace("toolbar_rect","toolbar_rect.shrink2(inset)")).length,1);
  const bandSource="fn group_frame(){composite_workflow::workflow_header(ui,top,id);composite_workflow::workflow_action_line(ui,bottom,id);}";
  const bandHits=source=>auditComposite(source,"workflow_board_ui.rs").filter(hit=>hit.rule.startsWith("owned role"));
  assert.equal(bandHits(bandSource).length,0);
  assert.equal(bandHits(bandSource.replace("top,id","top.shrink2(inset),id")).length,1);
  assert.equal(bandHits(bandSource.replace("bottom,id","top,id")).length,1);
  const popupSample='fn bounded_modal_window(){let width=modal_bounded_content_width(area.width(),preferred);modal_window(ctx,title,id,area).default_width(width).min_width(width).max_width(width)}';
  const listSample='fn toolbar_list_region(){self.toolbar_body_region(area_height,|host,height|crate::scrollbar::fixed_result_viewport(host,id,height,contents).1)} fn toolbar_body_region(){let height=modal_body_height_budget(area_height-(modal_master_header_with_toolbar_height()-theme::MODAL_HEADER_HEIGHT),false);self.body_region(|host|contents(host,height))}';
  const boundedHits=source=>auditComposite(source,"popup/mod.rs").filter(hit=>hit.rule.startsWith("bounded popup composition")&&(hit.rule.includes(":bounded_modal_window ")||hit.rule.includes(":toolbar_list_region ")||hit.rule.includes(":toolbar_body_region ")));
  assert.equal(boundedHits(popupSample+listSample).length,0);
  assert.ok(boundedHits(popupSample.replace("max_width(width)","max_width(500.0)")+listSample).length>0);
  assert.ok(boundedHits(popupSample+listSample.replace("area_height-(modal_master_header_with_toolbar_height()-theme::MODAL_HEADER_HEIGHT)","area_height")).length>0);
  assert.ok(boundedHits(popupSample+listSample.replace("id,height,contents","id,100.0,contents")).length>0);
  const toolbarRoleSample="fn show_page(){crate::ui_layout::management_toolbar_pair(section,crate::ui_layout::ToolbarRole::Client,|slot,part|match part{crate::ui_layout::ToolbarPart::Search=>self.list_search(slot,Arc::clone(&gateway)),crate::ui_layout::ToolbarPart::Actions=>self.list_toolbar_actions(slot,Arc::clone(&gateway)),});} fn search_tag_editor(){crate::ui_layout::management_status_line(panel,notice,notice,false);}";
  const roleHits=(source,file)=>auditComposite(source,file).filter(hit=>hit.rule.startsWith("management toolbar role"));
  assert.equal(roleHits(toolbarRoleSample,"client_manager.rs").length,0);
  assert.ok(roleHits(toolbarRoleSample.replace("ToolbarRole::Client","ToolbarRole::Category"),"client_manager.rs").length>0);
  assert.ok(roleHits(toolbarRoleSample.replace("self.list_search(slot,Arc::clone(&gateway))","{if false{self.list_search(slot,Arc::clone(&gateway));}}"),"client_manager.rs").length>0);
  assert.ok(roleHits(toolbarRoleSample.replace("ToolbarRole::Client","ToolbarPair{}"),"client_manager.rs").length>0);
  assert.ok(roleHits(toolbarRoleSample.replace("management_status_line(panel,notice,notice,false)","fixed_status_slot(panel,500.0,30.0,notice,notice,ink)"),"client_manager.rs").length>0);
  assert.ok(roleHits(toolbarRoleSample.replace("management_status_line(panel,notice,notice,false)","management_status_line(panel,notice,notice,true)"),"client_manager.rs").length>0);
  const recordSample="fn record_heading(){ui.add(egui::Label::new(typography::subsection_heading(title)).wrap());if !metadata.is_empty(){ui.add(egui::Label::new(typography::caption(metadata)).wrap());}}";
  const recordHits=source=>auditComposite(source,"card/mod.rs").filter(hit=>hit.rule.startsWith("record information hierarchy")&&hit.rule.includes(":record_heading "));
  assert.equal(recordHits(recordSample).length,0);
  assert.ok(recordHits(recordSample.replace("subsection_heading(title)","caption(title)")).length>0);
  assert.ok(recordHits(recordSample.replace(".wrap()",".truncate()")).length>0);
  const auditSample="fn audit_panel(){for change in changes{crate::card::record_heading(ui,&change.title,&kst(&change.at));}}";
  const auditHits=source=>auditComposite(source,"order_history_detail.rs").filter(hit=>hit.rule.startsWith("record information hierarchy")&&hit.rule.includes(":audit_panel "));
  assert.equal(auditHits(auditSample).length,0);
  assert.ok(auditHits(auditSample.replace("crate::card::record_heading(ui,&change.title,&kst(&change.at))","ui.label(typography::subsection_heading(&change.title))")).length>0);
  assert.ok(auditHits(auditSample.replace("crate::card::record_heading(ui,&change.title,&kst(&change.at));","if false{crate::card::record_heading(ui,&change.title,&kst(&change.at));}")).length>0);
  const hitSample='fn workflow_shipment_hit(){let id=match target{Confirmed=>Id::new(("workflow-shipment",shipment_id,in_preview)),Pending=>Id::new(("pending-reception-row",draft_id,index,in_preview))};let response=ui.interact(row.rect,id,Sense::click());if hover_enabled{workflow_shipment_hover(ui,&response,chosen,previewed);}response}';
  const hitChecks=source=>auditComposite(source,"composite_workflow.rs").filter(hit=>hit.rule.startsWith("workflow native geometry")&&hit.rule.includes(":workflow_shipment_hit "));
  assert.equal(hitChecks(hitSample).length,0);
  assert.ok(hitChecks(hitSample.replace("row.rect","other_rect")).length>0);
  assert.ok(hitChecks(hitSample.replace("shipment_id,in_preview","shipment_id,false")).length>0);
  assert.ok(hitChecks(hitSample.replace("if hover_enabled","if true")).length>0);
  const manualSample="fn show(){let cells=crate::composite_reception::reception_item_money_row();let hit=crate::composite_reception::reception_freight_money_row();if cells.remove_clicked{}if hit.clicked(){}self.selected_cell_editor_on_rect(items_ui,hit.rect,hit.rect,false,busy);}";
  const manualHits=source=>auditComposite(source,"manual_workspace.rs").filter(hit=>hit.rule.startsWith("workflow native geometry"));
  assert.equal(manualHits(manualSample).length,0);
  assert.ok(manualHits(manualSample.replace("items_ui,hit.rect,hit.rect,false,busy","items_ui,rect,rect,false,busy")).length>0);
  assert.ok(manualHits(manualSample.replace("hit.clicked()","true")).length>0);
  const selectionSample="fn group_frame(){workflow_shipment_hit(ui,&label,WorkflowShipmentTarget::Confirmed{shipment_id:ship.id.as_str(),in_preview},open||in_preview,chosen,previewed);if (open||in_preview)&&response.clicked(){event=Some(Event::SelectShipment(Selection{group_id:group.id.clone(),order_id:ship.order_id.clone(),shipment_id:ship.id.clone()}));}} fn pending_frame(){workflow_shipment_hit(ui,&response,WorkflowShipmentTarget::Pending{draft_id:draft.id.as_str(),index:0usize,in_preview},open,false,false);if open&&action.clicked(){event=Some(Event::SelectPending(draft.id.clone()));}workflow_shipment_hit(ui,&response,WorkflowShipmentTarget::Pending{draft_id:draft.id.as_str(),index,in_preview},open,chosen,previewed);if open&&action.clicked(){event=Some(Event::SelectPendingRecipient(PendingTarget::recipient(&draft.id,recipient_id)));}}";
  const selectionHits=source=>auditComposite(source,"workflow_board_ui.rs").filter(hit=>hit.rule.startsWith("workflow native geometry: workflow_board_ui.rs:"));
  assert.equal(selectionHits(selectionSample).length,0);
  for(const guard of ["if (open||in_preview)&&response.clicked(){event=Some(Event::SelectShipment(Selection{","if open&&action.clicked(){event=Some(Event::SelectPending(draft.id.clone()));}","if open&&action.clicked(){event=Some(Event::SelectPendingRecipient(PendingTarget::recipient(&draft.id,recipient_id)));}"]){
    assert.ok(selectionHits(selectionSample.replace(guard,guard.replace(".clicked()",".hovered()"))).length>0);
  }
  console.log("EGUI_COMPOSITE_UI_SELFTEST_PASS",54);
}

function selfTest(){
  const file="settings_view.rs";
  const old='fn show_business_modal(){ui.label(typography::caption("필요한 정보를 입력하세요."));}';
  assert.equal(auditUiCopy(old,file,old).length,0);
  assert.equal(auditUiCopy(old,file).length,1);
  assert.equal(auditUiCopy(old.replace("caption","body"),file,old).length,1);
  assert.equal(auditUiCopy('fn show_business_modal(){ui.label("종사업장번호는 해당하는 경우에만 입력하세요.");}',file).length,1);
  assert.equal(auditUiCopy('fn show_business_modal(){crate::input::flexible_text_field(ui,&mut v,w,"해당 시 입력");}',file).length,0);
  assert.equal(auditUiCopy('fn other(){crate::input::flexible_text_field(ui,&mut v,w,"해당 시 입력");}',file).length,1);
  assert.equal(auditUiCopy('fn other(){ui.label(typography::field_label("상호명"));ui.label(value);}',file).length,0);
  const cases=[
    ["composite_workflow.rs","fn workflow_auxiliary_at(){crate::button::workflow_fixed_action(ui,id,rect,action,enabled);}",0],
    ["workflow_board_ui.rs","fn workflow_auxiliary_at(){crate::button::workflow_fixed_action(ui,id,rect,action,enabled);}",1],
    ["composite_workflow.rs","fn workflow_primary_at(){crate::button::workflow_fixed_action(ui,id,rect,action,enabled);}",0],
    ["workflow_board_ui.rs","fn workflow_primary_at(){painter.rect_filled(rect,5.0,fill);}",1],
    ["workflow_board_ui.rs","fn other(){painter.rect_stroke(rect,5.0,stroke,kind);}",1],
    ["workflow_board_ui.rs","fn workflow_auxiliary_at(){crate::button::paint_workflow_auxiliary_content(p,r,a,c);}",1],
    ["workflow_board_ui.rs","fn workflow_header(){theme::paint_bordered_surface(p,r,5.0,c,b);}",1],
    ["workflow_board_ui.rs","fn workflow_action_line(){ui.interact(rect,id,sense);}",1],
    ["workflow_board_ui.rs","fn other(){crate::button::action(ui,label,role,enabled);}",1],
    ["workflow_board_ui.rs","fn other(){crate::button::workflow_fixed_action(ui,id,rect,action,enabled);}",1],
    ["workflow_board_ui.rs","fn workflow_compact_rows(){painter.rect_filled(divider,0.0,theme::surface_palette(theme::SurfaceRole::WorkflowCard,theme::VisualState::Normal).border);painter.rect_filled(divider,0.0,theme::surface_palette(theme::SurfaceRole::WorkflowCard,theme::VisualState::Normal).border);}",2],
    ["composite_workflow.rs","#[cfg(test)] fn t(){painter.rect_filled(rect,5.0,fill);} fn workflow_primary_at(){crate::button::workflow_fixed_action(ui,id,rect,action,enabled);}",0],
    ["workflow_board_ui.rs","fn other(){/* painter.rect_filled(r,5.0,c); */ let note=\"crate::button::action(ui,label,role,enabled)\";}",0],
    ["product_manager.rs","fn render(){egui::ScrollArea :: both ( );}",1],
    ["main.rs","fn render(){egui::ScrollArea::both();}",1],
    ["alias_manager.rs","fn show_page(){egui::ScrollArea::vertical();}",1],
    ["new_screen.rs","fn render(){ScrollArea::horizontal();}",1],
    ["theme.rs","fn wrong(){ScrollArea::new([true,true]);}",1],
    ["new_screen.rs","fn render(){ScrollArea::neither();}",1],
    ["components.rs","fn wrong(){egui::ScrollArea::vertical();}",1],
    ["scrollbar/mod.rs","fn scroll_area(){egui::ScrollArea::vertical();egui::ScrollArea::horizontal();egui::ScrollArea::both();}",0],
    ["components.rs","fn scroll_area(){egui::ScrollArea::vertical();}",1],
    ["scrollbar/mod.rs","fn management_scroll_style(){egui::style::ScrollStyle::solid();}",0],
    ["theme.rs","fn wrong(){egui::style::ScrollStyle::solid();}",1],
    ["checkbox/mod.rs","fn checkbox(){egui::Checkbox::new(value,label);}",0],
    ["components.rs","fn checkbox(){egui::Checkbox::new(value,label);}",1],
    ["popup/mod.rs","fn bad(){egui::Window::new(label);}",2],
    ["card/mod.rs","fn preview_surface_frame(){egui::Frame::new();}",0],
    ["new_screen.rs","fn wrong(){theme::section_frame();}",1],
    ["new_screen.rs","fn render(){crate::scrollbar::scroll_area(crate::scrollbar::ScrollAxes::Vertical);}",0],
    ["new_screen.rs","fn wrong(){components::scroll_area(axes);}",1],
    ["alias_manager.rs","fn render(){crate::table::register_rows(ui,height,width,id,draw);}",0],
    ["main.rs","#[cfg(test)] mod tests {fn t(){egui::ScrollArea::vertical();}} fn render(){egui::ScrollArea::horizontal();}",1],
    ["new_screen.rs","fn render(){egui::Button :: new ( \"x\" );}",1],
    ["new_screen.rs","fn render(){ui.on_hover_text(\"x\");}",1],
    ["new_screen.rs","fn render(){egui::CollapsingHeader::new(title);}",1],
    ["button/mod.rs","fn collapsing_header(){egui::CollapsingHeader::new(title);}",0],
    ["components.rs","fn collapsing_header(){egui::CollapsingHeader::new(title);}",1],
    ["components.rs","fn other(){egui::CollapsingHeader::new(title);}",1],
    ["new_screen.rs","fn render(){egui::Slider::new(value,range);}",1],
    ["input/mod.rs","fn ocr_zoom_slider(){egui::Slider::new(value,range);}",0],
    ["new_screen.rs","fn render(){ui.selectable_value(a,b,c);}",1],
    ["components.rs","fn management_dropdown_option_inner(){ui.selectable_value(a,b,c);}",1],
    ["dropdown/mod.rs","fn management_dropdown_option_inner(){ui.selectable_value(a,b,c);}",0],
    ["dropdown/mod.rs","fn other(){ui.selectable_value(a,b,c);}",1],
    ["dropdown/mod.rs","fn management_dropdown_trigger_inner(){egui::Button::new(label);}",0],
    ["dropdown/mod.rs","fn other(){egui::Button::new(label);}",1],
    ["button/mod.rs","fn action_with_palette(){egui::Button::new(label);}",0],
    ["button/mod.rs","fn window_control(){egui::Button::new(label);}",0],
    ["button/mod.rs","fn date_navigation_segment_button_with_fill(){egui::Button::new(label);}",0],
    ["button/mod.rs","fn other(){egui::Button::new(label);}",1],
    ["button/mod.rs","fn calendar_day(){egui::Button::new(label);}",0],
    ["button/mod.rs","fn bordered_choice(){egui::Button::new(label);}",0],
    ["new_screen.rs","fn wrong(){components::money_field(ui,v,true);}",1],
    ["new_screen.rs","fn wrong(){theme::action(ui,label,role,true);}",1],
    ["components.rs","fn wrong(){egui::Button::new(label);}",1],
    ["button/mod.rs","fn action_with_palette(){egui::TextEdit::singleline(value);}",1],
    ["input/mod.rs","fn singleline_editor(){egui::TextEdit::singleline(value);}",0],
    ["input/mod.rs","fn multiline_editor(){egui::TextEdit::multiline(value);}",0],
    ["input/mod.rs","fn other(){egui::TextEdit::singleline(value);}",1],
    ["input/mod.rs","fn other(){egui::TextEdit::multiline(value);}",1],
    ["input/mod.rs","fn singleline_editor(){egui::Button::new(label);}",1],
    ["new_screen.rs","fn render(){Color32::from_rgb(1,2,3);}",1],
    ["theme.rs","const INK:Color32=Color32::from_rgb(1,2,3);",0],
    ["new_screen.rs","fn render(){FontId::proportional(16.0);}",1],
    ["new_screen.rs","fn render(){FontId::proportional(typography::FONT_BODY);}",0],
    ["new_screen.rs","fn render(){FontId::monospace(typography::FONT_BODY);}",1],
    ["typography.rs","fn render(){FontId::monospace(16.0);}",0],
    ["new_screen.rs","fn render(){RichText::new(label);}",1],
    ["typography.rs","fn render(){RichText::new(label);}",0],
    ["new_screen.rs","fn render(){ctx.set_fonts(fonts);}",1],
    ["new_screen.rs","fn render(){response.on_hover_ui(|ui|{});}",1],
    ["new_screen.rs","fn render(){egui::Area::new(id);}",1],
    ["overlay.rs","fn area(){egui::Area::new(id);}",0],
    ["new_screen.rs","fn render(){egui::Popup::menu(&response);}",1],
    ["new_screen.rs","fn render(){ctx.set_sublayer(a,b);}",1],
    ["new_screen.rs","fn render(){memory.set_modal_layer(layer);}",1],
    ["overlay.rs","fn activate_modal(){memory.set_modal_layer(layer);}",0],
    ["components.rs","fn nested(){modal_window(ctx,title,id,area).order(egui::Order::Foreground);}",1],
    ["new_screen.rs","fn render(){ui_primitives::section_divider(ui);}",0],
    ["new_screen.rs","fn render(){ui_primitives::soft_divider(ui);}",1],
    ["order_history_detail.rs","fn payment_panel(){ui_primitives::soft_divider(ui);}",0],
    ["order_history_detail.rs","fn payment_panel(){ui_primitives::soft_divider(ui);ui_primitives::soft_divider(ui);}",1],
    ["settings_view.rs","fn other(){ui_primitives::soft_divider(ui);}",1],
    ["components.rs","fn wrong(){egui::TextEdit::singleline(value);}",1],
    ["components.rs","fn singleline_editor(){egui::TextEdit::singleline(value);}",1],
    ["components.rs","fn multiline_editor(){egui::TextEdit::multiline(value);}",1],
    ["ui_primitives.rs","fn overflow_tooltip(){response.on_hover_text(full);}",0],
    ["components.rs","fn overflow_tooltip(){response.on_hover_text(full);}",1],
    ["new_screen.rs","fn wrong(){components::section_divider(ui);}",1],
    ["components.rs","fn wrong(){response.on_hover_text(full);}",1],
    ["new_screen.rs","// egui::Button::new(\nfn a(){let x=r#\"ui.on_hover_text(x)\"#;}",0],
    ["new_screen.rs","#[cfg(test)] mod tests {fn a(){egui::Button::new(\"x\");}} fn render(){ui.checkbox(x);}",1],
    ["new_screen.rs","fn a(){#[cfg(test)] record();ui.checkbox(x);}",1],
    ["excel_manager.rs","fn render(){painter.rect_filled(r,0.0,theme::TABLE_HEADER_OUTLINE);}",2],
    ["new_screen.rs","fn render(){components::table_header(ui,x);}",1],
    ["product_manager.rs","fn render(){painter.line_segment([r.left_bottom(),r.right_bottom()],stroke);}",1],
    ["product_manager.rs","fn render(){theme::paint_bordered_surface(p,r,0,c,b);}",1],
    ["product_manager.rs","fn render(){theme::paint_soft_rule(p,r);}",1],
    ["order_history_manager.rs","fn show_page(){theme::paint_bordered_surface(row_ui.painter(),block_rect,theme::ORDER_HISTORY_RECIPIENT_BLOCK_RADIUS,theme::PANEL,theme::DIVIDER);}",1],
    ["order_history_manager.rs","fn show_page(){card::paint_shipment_detail_surface(row_ui,block_rect,theme::PANEL,false);}",0],
    ["new_screen.rs","fn render(){crate::table::shipment_detail_cells(b,w,g);painter.rect_filled(r,0.0,ink);}",1],
    ["excel_manager.rs","fn render(){painter.rect_filled(r,0.0,theme::DIVIDER);}",1],
    ["product_manager.rs","fn render(){let c=theme::TABLE_ROW_ALT_BG;}",1],
    ["product_manager.rs","fn render(){let c=std::array::from_fn(|i|Rect::from_min_size(p,w));}",1],
    ["client_manager.rs","fn render(){let c=std::array::from_fn(|i|i.to_string());}",0],
    ["new_screen.rs","fn render(){crate::table::management_table_cells(p,w,h,g);painter.rect_filled(r,0.0,ink);}",1],
    ["new_screen.rs","fn render(){crate::table::management_table_cells(p,w,h,g);crate::table::management_table_column_rules(ui,r,c,g);}",0],
    ["new_screen.rs","fn render(){components::management_row_striped(ui,id,c,t,i);}",1],
    ["order_history_manager.rs","fn paint_history_branch(){painter.line_segment([egui::pos2(x,center),egui::pos2(tip,center)],stroke);}",0],
    ["order_history_manager.rs","fn paint_history_branch(){painter.line_segment([egui::pos2(x,center),egui::pos2(tip,center)],stroke);painter.line_segment([egui::pos2(x,center),egui::pos2(tip,center)],stroke);painter.line_segment([egui::pos2(x,center),egui::pos2(tip,center)],stroke);}",1],
    ["order_history_manager.rs","fn paint_history_branch(){painter.line_segment([a,b],stroke);}",1],
    ["freight_manager.rs","fn show_groups(){painter.rect_filled(row_rect,0.0,background);}",1],
    ["freight_manager.rs","fn other(){painter.rect_filled(row_rect,0.0,background);}",1],
    ["main.rs","fn a(){table::fixed_row();} fn source_section(){painter.rect_filled(body_rect,0.0,theme::surface_palette(theme::SurfaceRole::Workspace,theme::VisualState::Normal).fill);}",0],
    ["main.rs","fn a(){table::fixed_row();} fn source_section(){painter.rect_filled(body_rect,0.0,theme::surface_palette(theme::SurfaceRole::Workspace,theme::VisualState::Normal).fill);painter.rect_filled(body_rect,0.0,theme::surface_palette(theme::SurfaceRole::Workspace,theme::VisualState::Normal).fill);}",1],
    ["main.rs","fn a(){table::fixed_row();} fn source_section(){painter.rect_filled(body_rect,0.0,theme::surface_palette(theme::SurfaceRole::Input,theme::VisualState::Normal).fill);}",1],
    ["main.rs","fn a(){table::fixed_row();} fn other(){painter.rect_filled(body_rect,0.0,theme::surface_palette(theme::SurfaceRole::Workspace,theme::VisualState::Normal).fill);}",1],
    ["model_group_manager.rs","fn show_page(){table::registry_table();painter.rect_filled(separator,0.0,theme::BORDER);}",1],
    ["model_group_manager.rs","fn show_page(){table::registry_table();painter.rect_filled(separator,0.0,theme::BORDER);painter.rect_filled(row_rect,0.0,theme::BORDER);}",2],
    ["product_manager.rs","#[cfg(test)] fn t(){painter.rect_filled(r,0.0,c);} fn render(){crate::table::management_table_cells(p,w,h,g);}",0],
  ];
  for(const [file,source,count] of cases){
    // Existing compact fixtures must also exercise the production advisory
    // argument: those violations are not advisory.
    if(source.includes("soft_divider(")){
      const review=[];
      assert.equal(audit(source,file,false,review).length,count,source);
      assert.equal(review.filter(hit=>hit.rule.includes("compact divider")).length,0,source);
      assert.equal(auditDividerContracts(productionTokens(source),file).length,count,source);
    }else assert.equal(audit(source,file).length,count,source);
  }
  for(const retired of ["apply_table_row_colors","management_readonly_table_row_advance","management_readonly_table_content_width"]){
    assert.ok(audit("fn render(){theme::"+retired+"(ui);}","future_screen.rs").some(h=>h.rule.includes("retired table entry")));
  }
  const reserved="fn show(){table::registry_table_reserved_rows(ui,id,l,c,10,n,None,t,d);}";
  assert.equal(audit(reserved,"future_screen.rs").length,0);
  assert.ok(audit(reserved.replace(";}", ";ui.painter().rect_filled(rect,0.0,fill);}"),"future_screen.rs").some(h=>h.rule.includes("raw table painter")));
  for(const name of restrictedRowPaint.keys()){
    assert.ok(audit("fn show(){table::"+name+"(ui,rect,0);}","future_screen.rs").some(h=>h.rule.includes("row owner bypass")));
    assert.ok(audit("fn show(){"+name+"(ui,rect,0);}","future_screen.rs").some(h=>h.rule.includes("row owner bypass")));
  }
  assert.ok(audit("fn show(){egui::Grid::new(id).striped(true);}","future_screen.rs").some(h=>h.rule.includes("native Grid")));
  assert.equal(audit("fn date_calendar(){egui::Grid::new(id);}","navigation.rs").length,0);
  assert.ok(audit("fn unrelated(){egui::Grid::new(id);}","navigation.rs").some(h=>h.rule.includes("native Grid")));
  // This synthetic file omits both the list and the detail renderer.
  const registry="fn show_editor(){table::registry_table();table::registry_cell();table::registry_cell();table::registry_cell();table::registry_actions();}";
  assert.equal(audit(registry,"model_group_manager.rs",true).filter(hit=>hit.rule.includes("show_editor requires")).length,0);
  assert.equal(audit(registry.replace("table::registry_cell();",""),"model_group_manager.rs",true).filter(hit=>hit.rule.includes("show_editor requires")).length,1);
  assert.equal(audit(registry.replace("table::registry_cell();","fake::registry_cell();"),"model_group_manager.rs",true).filter(hit=>hit.rule.includes("show_editor requires")).length,1);
  const missingProduct=audit("fn show_catalog_surface(){}","product_manager.rs",true);
  assert.equal(missingProduct.filter(hit=>hit.rule.includes("product_manager.rs:show_catalog_surface requires ")).length,8);
  assert.equal(missingProduct.filter(hit=>hit.rule.includes("product_manager.rs:show_detail requires ")).length,1);
  assert.equal(missingProduct.length,9);
  assert.equal(audit("fn show(){crate::table::show(ui,h,c);crate::table::fixed_rows(ui,v,id,h,n,c);crate::table::row_scope(ui,id,r,c);crate::composite_client::management_row(ui,id,c,t,i);crate::table::management_client_header(ui,h,c,l,w,s);}","client_chooser.rs",true).length,0);
  const workflowContractHits=source=>audit(source,"composite_workflow.rs",true)
    .filter(hit=>hit.rule.startsWith("missing shared workflow contract:"));
  assert.equal(workflowContractHits("fn workflow_primary_at(){}").length,5);
  assert.equal(workflowContractHits("fn workflow_primary_at(){crate::button::workflow_fixed_action(ui,id,r,a,e);} fn workflow_header(){workflow_menu();} fn workflow_action_line(){workflow_primary_at();workflow_signals();crate::button::workflow_fixed_action(ui,id,r,a,e);}").length,0);
  const missing=(source,file,scope)=>audit(source,file,true)
    .filter(hit=>hit.rule.startsWith("missing shared table contract: "+scope+" requires "));
  const historyScope="table/mod.rs:history_detail_geometry";
  assert.equal(missing("fn history_detail_geometry(){shipment_detail_cells(b,w,g);}","table/mod.rs",historyScope).length,0);
  assert.equal(missing("fn history_detail_geometry(){management_table_cells(p,w,h,g);}","table/mod.rs",historyScope).length,1);
  const commonScope="table/mod.rs:shipment_detail_cells";
  assert.equal(missing("fn shipment_detail_cells(){let c=shipment_detail_content(b);management_table_cells(p,w,h,g);}","table/mod.rs",commonScope).length,0);
  assert.equal(missing("fn shipment_detail_cells(){shipment_detail_content(b);} fn management_table_cells(){}","table/mod.rs",commonScope).length,1);
  const registryScope="table/mod.rs:registry_table";
  const minimumScope="table/mod.rs:registry_table_min_rows";
  const innerScope="table/mod.rs:registry_table_inner";
  assert.equal(missing("fn registry_table(){registry_table_inner();}","table/mod.rs",registryScope).length,0);
  assert.equal(missing("fn registry_table(){} fn unrelated(){registry_table_inner();}","table/mod.rs",registryScope).length,1);
  assert.equal(missing("fn registry_table(){fake::registry_table_inner();}","table/mod.rs",registryScope).length,1);
  assert.equal(missing("fn registry_table_min_rows(){registry_table_inner(n.max(m));}","table/mod.rs",minimumScope).length,0);
  assert.equal(missing("fn registry_table_min_rows(){registry_table_inner(n);}","table/mod.rs",minimumScope).length,1);
  const inner="fn registry_table_inner(){table::show();table::management_table_cells();table::header_columns();table::heading();fixed_rows_with_minimum_height();table::fixed_row_rect();table::fixed_row();}";
  assert.equal(missing(inner,"table/mod.rs",innerScope).length,0);
  assert.equal(missing(inner.replace("table::fixed_row();",""),"table/mod.rs",innerScope).length,1);
  const tableScope="table/mod.rs:fixed_row";
  const fixed="fn fixed_row(){row_scope();management_table_cells();paint_management_row_surface();body_column_region(r);management_table_column_rules();paint_management_row_edge();}";
  assert.equal(missing(fixed,"table/mod.rs",tableScope).length,0);
  assert.equal(missing(fixed.replace("paint_management_row_edge();",""),"table/mod.rs",tableScope).length,1);
  assert.equal(missing(fixed.replace("management_table_cells();","fake::management_table_cells();"),"table/mod.rs",tableScope).length,1);
  const tableShow="fn show(){let edges=GridEdgeCapture::begin(ui);let g=TableGeometry::new(l,b);edges.finish(g.frame);g.paint(ui);}";
  assert.equal(missing(tableShow,"table/mod.rs","table/mod.rs:show").length,0);
  assert.equal(missing("fn show(){} "+tableShow.replace("fn show","fn unrelated"),"table/mod.rs","table/mod.rs:show").length,4);
  assert.equal(missing(tableShow.replace("edges.finish(g.frame);",""),"table/mod.rs","table/mod.rs:show").length,1);
  assert.equal(missing("fn finish(){paint_frame(ui,outline_bounds(h,b));}","table/mod.rs","table/mod.rs:finish").length,0);
  assert.equal(missing("fn finish(){outline_bounds(h,b);}","table/mod.rs","table/mod.rs:finish").length,1);
  assert.equal(missing("impl TableGeometry{fn new(){outline_bounds(h,b);}}","table/mod.rs","table/mod.rs:TableGeometry::new").length,0);
  assert.equal(missing("impl TableGeometry{fn paint(){paint_rail_separator(p,r,f,b);paint_frame(ui,r);}}","table/mod.rs","table/mod.rs:TableGeometry::paint").length,0);
  assert.equal(missing("impl ReceptionInlineRail{fn paint(){paint_rail_separator(p,r,f,b);paint_frame_with_painter(p,r);}}","table/mod.rs","table/mod.rs:ReceptionInlineRail::paint").length,0);
  assert.equal(missing("impl TableGeometry{fn paint(){paint_frame(ui,r);}}","table/mod.rs","table/mod.rs:TableGeometry::paint").length,1);
  assert.equal(missing("impl ReceptionInlineRail{fn paint(){paint_frame(ui,r);}}","table/mod.rs","table/mod.rs:ReceptionInlineRail::paint").length,2);
  assert.equal(missing("fn paint_frame(){paint_frame_with_painter(p,r);}","table/mod.rs","table/mod.rs:paint_frame").length,0);
  assert.equal(missing("fn paint_frame(){}","table/mod.rs","table/mod.rs:paint_frame").length,1);
  assert.equal(missing("fn paint_frame_with_painter(){painter.with_shared_clip(r).rect_stroke(r,x,s,k);}","table/mod.rs","table/mod.rs:paint_frame_with_painter").length,0);
  assert.equal(missing("fn paint_frame_with_painter(){painter.with_shared_clip(r);}","table/mod.rs","table/mod.rs:paint_frame_with_painter").length,1);
  assert.equal(missing("fn virtual_fixed_rows(){management_table_row_body(b,w);strict_viewport_clip(b,v);management_table_row_body(row,w);row.restrict_shared_clip(r);}","table/mod.rs","table/mod.rs:virtual_fixed_rows").length,0);
  assert.equal(missing("fn virtual_fixed_rows(){management_table_row_body(b,w);management_table_row_body(row,w);row.restrict_shared_clip(r);}","table/mod.rs","table/mod.rs:virtual_fixed_rows").length,1);
  assert.equal(missing(fixed.replace("row_scope();",""),"table/mod.rs",tableScope).length,1);
  assert.equal(missing("fn row_scope(){}","table/mod.rs","table/mod.rs:row_scope").length,1);
  assert.equal(missing("fn show_catalog_surface(){components::show();}","product_manager.rs","product_manager.rs:show_catalog_surface").length,8);
  assert.deepEqual([...sharedDependencies("use crate::{theme, typography}; fn a(){crate::overlay::x();}","button")],["theme","typography","overlay"]);
  assert.equal(sharedDependencies("// crate::components::x();\nfn a(){let s=\"components::x()\";}","button").size,0);
  assert.equal(dependencyCycles(new Map([["button",new Set(["theme"])],["theme",new Set()]])).length,0);
  assert.equal(dependencyCycles(new Map([["button",new Set(["components"])],["components",new Set(["button"])]] )).length,1);
  console.log("EGUI_SHARED_UI_SELFTEST_PASS",cases.length+40);
}

// UI dependency layers: shared primitives never reach upward into screen
// orchestration or the business database. Same-layer references are allowed
// only when acyclic. Presentation-only adapters are explicit graph members.
const dependencyLayers=[
  ["ui_geometry","ui_pixel_paint"],
  ["ui_tokens","ui_effects","launch_profile","display_format","user_error","overlay","cell_navigation","highlight_native"],
  ["theme","view_state","window_state","highlight"],
  ["typography","scrollbar","layout","holiday_calendar"],
  ["ui_primitives","source_highlight","text_fit"],
  ["floating_notice","drag_drop"],
  ["button","input","checkbox"],
  ["card","category_tree","navigation","dropdown","one_touch"],
  ["table","popup","status_notice"],
  ["ui_layout"],
  ["composite_client","composite_reception","composite_workflow","components"]
];
const dependencyRank=new Map(dependencyLayers.flatMap((layer,index)=>layer.map(name=>[name,index])));
const dependencyOwners=new Set(dependencyRank.keys());
// #[path] gives this adapter a separate crate-level identity.
function dependencyOwner(file){
  if(file==="highlight/native.rs")return "highlight_native";
  if(file==="ui_layout/geometry.rs")return "ui_geometry";
  if(file==="ui_layout/pixel_paint.rs")return "ui_pixel_paint";
  return file.includes("/")?file.split("/")[0]:file.replace(/\.rs$/,"");
}
function sharedDependencies(source,owner,includeExternal=false){
  const v=productionTokens(source).map(t=>t.v),out=new Set();
  const add=(name,explicit=false)=>{
    if(name!==owner&&(dependencyOwners.has(name)||
      (includeExternal&&explicit&&/^[a-z_][a-z_0-9]*$/.test(name??"")&&!["self","super","crate","ui_test_support"].includes(name))))
      out.add(name);
  };
  for(let i=0;i<v.length;i++){
    // The geometry submodule has independent ownership and does not
    // depend on the screen composition facade that re-exports it.
    if(v[i]==="crate"&&v[i+1]==="::"&&v[i+2]==="ui_layout"&&v[i+3]==="::"&&["geometry","pixel_paint"].includes(v[i+4])){
      add(v[i+4]==="geometry"?"ui_geometry":"ui_pixel_paint");i+=4;continue;
    }
    if(v[i]==="ui_layout"&&v[i+1]==="::"&&["geometry","pixel_paint"].includes(v[i+2])){
      add(v[i+2]==="geometry"?"ui_geometry":"ui_pixel_paint");i+=2;continue;
    }
    if(owner==="ui_layout"&&["geometry","pixel_paint"].includes(v[i])&&v[i+1]==="::"){
      add(v[i]==="geometry"?"ui_geometry":"ui_pixel_paint");continue;
    }
    // Qualified references plus imported aliases: the original crate
    // root is recorded at its import, even when the alias is used later.
    if(v[i]==="crate"&&v[i+1]==="::"&&v[i+2]!=="{")add(v[i+2],true);
    if(v[i+1]==="::"&&v[i-1]!=="mod")add(v[i]);
    if(v[i]==="crate"&&v[i+1]==="::"&&v[i+2]==="{"){
      let depth=1,entry=true;
      for(let j=i+3;j<v.length&&depth;j++){
        if(v[j]==="{"){depth++;continue;}
        if(v[j]==="}"){depth--;continue;}
        if(depth===1&&v[j]===","){entry=true;continue;}
        if(depth===1&&entry){add(v[j],true);entry=false;}
      }
    }
  }
  return out;
}
function dependencyBoundaryViolations(owner,deps){
  const hits=[];
  for(const dep of deps){
    if(!dependencyRank.has(dep)){
      hits.push(owner+": shared UI imports non-UI module "+dep);
    }else if(dependencyRank.get(dep)>dependencyRank.get(owner)){
      hits.push(owner+": upward UI dependency on "+dep);
    }
  }
  return hits;
}
function dependencyBoundarySelfTest(){
  assert.equal(dependencyOwner("highlight/native.rs"),"highlight_native");
  assert.equal(dependencyOwner("ui_layout/geometry.rs"),"ui_geometry");
  assert.equal(dependencyOwner("ui_layout/pixel_paint.rs"),"ui_pixel_paint");
  assert.deepEqual([...sharedDependencies("use crate::ui_layout::pixel_paint::PaintRect;","popup",true)],["ui_pixel_paint"]);
  assert.equal(dependencyBoundaryViolations("category_tree",new Set(["drag_drop","theme"])).length,0);
  assert.equal(dependencyBoundaryViolations("drag_drop",new Set(["typography","ui_geometry","overlay","highlight"])).length,0);
  assert.deepEqual([...sharedDependencies("use crate::ui_layout::geometry::SharedAllocationExt;","card",true)],["ui_geometry"]);
  assert.deepEqual([...sharedDependencies("pub(crate) use geometry::{aligned_rect};","ui_layout",true)],["ui_geometry"]);
  assert.equal(dependencyBoundaryViolations("card",new Set(["ui_geometry"])).length,0);
  assert.equal(dependencyBoundaryViolations("ui_geometry",new Set(["card"])).length,1);
  assert.equal(dependencyOwner("highlight/mod.rs"),"highlight");
  assert.equal(dependencyOwner("table/mod.rs"),"table");
  assert.equal(dependencyCycles(new Map([
    ["theme",new Set(["highlight_native"])],
    ["highlight_native",new Set(["theme"])]
  ])).length,1);
  assert.deepEqual([...sharedDependencies("use crate::{theme as colors, gateway::{X,Y}};","button",true)],["theme","gateway"]);
  assert.deepEqual(dependencyBoundaryViolations("button",new Set(["theme","gateway"])),["button: shared UI imports non-UI module gateway"]);
  assert.deepEqual(dependencyBoundaryViolations("input",new Set(["popup"])),["input: upward UI dependency on popup"]);
  assert.equal(dependencyBoundaryViolations("scrollbar",new Set(["view_state","theme"])).length,0);
  assert.equal(dependencyBoundaryViolations("layout",new Set(["window_state","ui_tokens"])).length,0);
  assert.equal(dependencyBoundaryViolations("window_state",new Set(["launch_profile"])).length,0);
  assert.equal(sharedDependencies("fn a(){} #[cfg(test)] mod tests {use crate::gateway;}","button",true).size,0);
  assert.equal(sharedDependencies("fn a(){let s=\"crate::gateway\";}","button",true).size,0);
}
function dependencyCycles(graph){
  const visited=new Set(),active=new Set(),stack=[],cycles=[];
  function visit(name){
    if(active.has(name)){cycles.push([...stack.slice(stack.indexOf(name)),name]);return;}
    if(visited.has(name))return;
    visited.add(name);active.add(name);stack.push(name);
    for(const next of graph.get(name)||[])visit(next);
    stack.pop();active.delete(name);
  }
  for(const name of graph.keys())visit(name);
  return cycles;
}

// Exact role contracts: protect shared values without banning legitimate
// equal-sized independent roles, geometry fixtures, or icon strokes.
export function designTokenViolations(source,file){
  const code=productionTokens(source).map(t=>t.v).join(" ");
  const required={
    "theme.rs":[
      "INTERACTION_BLUE_TINT : Color32 = accent_with_alpha ( BLUE_RGB , 20 )",
      "MANUAL_ASSIGNMENT_TINT : Color32 = INTERACTION_BLUE_TINT",
      "BUTTON_HOVER_TINT : Color32 = accent_with_alpha ( BLUE_RGB , 66 )",
      "BUTTON_HOVER_LIGHT_BG : Color32 = Color32 :: from_rgb ( 143 , 197 , 255 )",
      "BUTTON_HOVER_BORDER_WIDTH : f32 = 2.0",
      "RECIPIENT_PHONE_COLUMN_GAP : f32 = SPACE_4",
      "ACTION_EMPHASIZED_HEIGHT : f32 = ACTION_STANDARD_HEIGHT",
      "FREIGHT_SUMMARY_PADDING_Y : f32 = SPACE_12",
      "PANEL_GAP : f32 = SPACE_6",
      "MANAGEMENT_TITLE_TOP_INSET : f32 = SPACE_12",
      "MANAGEMENT_TABLE_ALTERNATE_FILL : Color32 = CHARCOAL_SOFT_SURFACE",
      "SUBTLE_BOUNDARY : Color32 = Color32 :: from_rgb ( 59 , 57 , 65 )",
      "MANAGEMENT_TABLE_ROW_RULE : Color32 = SUBTLE_BOUNDARY",
      "MANAGEMENT_TABLE_COLUMN_RULE : Color32 = SUBTLE_BOUNDARY",
      "DISABLED_ACTION_BORDER : Color32 = SUBTLE_BOUNDARY",
      "MANAGEMENT_TITLE_TAB_GAP : f32 = SPACE_8",
      "MANAGEMENT_HEADER_CONTENT_GAP : f32 = SPACE_24",
      "MANAGEMENT_AUXILIARY_BODY_GAP : f32 = SPACE_12",
      "SETTINGS_CARD_STACK_GAP : f32 = SPACE_12",
      "SETTINGS_FOOTER_GAP : f32 = SPACE_8",
      "FREIGHT_SUMMARY_NUMBER_LINE_HEIGHT , FREIGHT_SUMMARY_LABEL_LINE_HEIGHT"
    ],
    "typography.rs":[
      "line_height : Some ( crate :: ui_tokens :: FREIGHT_SUMMARY_NUMBER_LINE_HEIGHT )",
      "line_height : Some ( crate :: ui_tokens :: FREIGHT_SUMMARY_LABEL_LINE_HEIGHT )",
      "FORM_INPUT_OPTICAL_SHIFT_Y : i8 = INPUT_TEXT_OPTICAL_SHIFT_Y",
      "MANAGEMENT_DATE_TEXT_OPTICAL_SHIFT_Y : i8 = INPUT_TEXT_OPTICAL_SHIFT_Y"
    ],
    "button/mod.rs":["theme :: button_visual ("],
    "input/mod.rs":["highlight :: States","focused : input . has_focus ( )","highlight :: Role :: RequiredInput"],
    "layout.rs":["SPLITTER : f32 = crate :: ui_tokens :: WORKSPACE_SPLITTER_WIDTH"],
    "ui_tokens.rs":["WORKSPACE_SPLITTER_WIDTH : f32 = SPACE_6"],
    "freight_manager.rs":["table :: editable_cell_hit ("],
    "order_history_detail.rs":["theme :: paint_bordered_surface ( ui . painter ( ) , rect , theme :: CONTROL_RADIUS"],
    "manual_workspace.rs":["drag_drop :: paint_target ("],
    "drag_drop.rs":["highlight :: Role :: DropHovered","highlight :: Role :: DropTarget"]
  };
  const hits=(required[file]||[]).filter(pattern=>!code.includes(pattern)).map(pattern=>"missing common token: "+pattern);
  if(file!=="theme.rs"&&file!=="table/mod.rs"&&/\b(?:MANAGEMENT_TABLE_ALTERNATE_FILL|MANAGEMENT_TABLE_ROW_RULE|MANAGEMENT_TABLE_COLUMN_RULE|paint_management_table_rule|management_table_rule_shape)\b/.test(code))hits.push("table grid ink outside shared table owner");
  if(file!=="typography.rs"&&code.includes("const WORKFLOW_VAT_FONT_SIZE"))hits.push("workflow VAT font belongs to typography");
  if(code.includes("theme :: WORKFLOW_VAT_FONT_SIZE"))hits.push("retired VAT font token path");
  return hits;
}
function designTokenSelfTest(){
  assert.equal(designTokenViolations("const SPLITTER:f32=6.0;","layout.rs").length,1);
  assert.equal(designTokenViolations("const SPLITTER:f32=crate::ui_tokens::WORKSPACE_SPLITTER_WIDTH;","layout.rs").length,0);
  assert.equal(designTokenViolations("const WORKFLOW_VAT_FONT_SIZE:f32=10.0;","theme.rs").includes("workflow VAT font belongs to typography"),true);
  assert.equal(designTokenViolations("fn icon(){Stroke::new(1.0,ink);}","screen.rs").length,0);
  assert.equal(designTokenViolations("fn paint(){crate::drag_drop::paint_target(ui,rect,hovered);}","manual_workspace.rs").length,0);
  assert.equal(designTokenViolations("fn paint(){}","manual_workspace.rs").length,1);
  assert.equal(designTokenViolations("fn paint(){let role=if hovered{crate::highlight::Role::DropHovered}else{crate::highlight::Role::DropTarget};}","drag_drop.rs").length,0);
  assert.equal(designTokenViolations("fn paint(){let role=crate::highlight::Role::DropTarget;}","drag_drop.rs").length,1);
}

// New managed form/menu callbacks may supply data and controls, but
// may not replace layout/style policy. Token-based, excluding tests/comments.
export function auditManagedLayout(source,file){
  if(file==="popup/mod.rs")return [];
  const tokens=productionTokens(source),v=tokens.map(t=>t.v),hits=[];
  const entries=new Set(["modal_form_stack","modal_section_stack","show_management_menu"]);
  const pairs=delimiterPairs(v);
  const forbidden=new Set(["spacing_mut","style_mut","visuals_mut","set_style",
    "set_min_width","set_max_width","set_width","set_min_height","set_max_height","set_height",
    "add_space","set_clip_rect","set_opacity","multiply_opacity","set_visuals"]);
  for(let i=0;i<v.length-1;i++){
    if(!entries.has(v[i])||v[i-1]==="fn")continue;
    const open=callOpen(v,pairs,i+1);
    if(open<0)continue;
    for(let j=open+1;j<pairs.get(open);j++){
      if(v[j]==="."&&forbidden.has(v[j+1])&&v[j+2]==="(")
        hits.push({line:tokens[j].line,rule:"managed layout override: "+v[j+1]+"; use a shared role"});
    }
  }
  // The approved role callbacks may render controls and handle events,
  // but not replace their owner's geometry. Retain the old form/menu
  // checks above, and exclude the owning implementation itself.
  const roleForbidden=new Set([...forbidden,"apply_shared_width","restrict_shared_clip","with_restricted_shared_clip",
    "use_owner_pane_clip","scope_builder","new_child","with_layout","horizontal","vertical",
    "set_fixed_height","reserve_min_height","reserve_min_size","apply_spacing_role"]);
  if(!testOnlyUiFile(file)){
    for(let i=0;i<v.length;i++){
      const role=roleEntry(v,i);
      if(!role?.prefix||role.owner==="composite_workflow"||file===roleOwnerFiles[role.owner]||
         v[i-2]!==role.owner||v[i-1]!=="::")continue;
      const open=callOpen(v,pairs,i+1);
      if(open<0)continue;
      const {next}=callPrefix(v,pairs,open,role.prefix);
      let toolbarSpacingSeen=false;
      for(let j=next;j<pairs.get(open);j++){
        const layoutFunction=["set_fixed_height","reserve_min_height","reserve_min_size","apply_spacing_role"].includes(v[j]);
        if(!roleForbidden.has(v[j])||(![".","::"].includes(v[j-1])&&!layoutFunction)||
           v[j-1]==="fn"||callOpen(v,pairs,j+1)<0)continue;
        const allowedHistorySpacing=file==="order_history_manager.rs"&&
          ["history_order_action_cell","history_shipment_action_cell"].includes(v[i])&&
          v[j]==="apply_spacing_role"&&v[j-2]==="ui_layout"&&!toolbarSpacingSeen&&
          v.slice(j+1,j+11).join(" ")==="( actions , crate :: ui_layout :: SpacingRole :: Toolbar"&&v[j+11]===")";
        if(allowedHistorySpacing){toolbarSpacingSeen=true;continue;}
        hits.push({line:tokens[j].line,rule:"owned role layout override: "+v[j]+" in "+v[i]});
      }
    }
  }
  // Native scrollbar style is assigned only by owning infrastructure.
  if(!["scrollbar/mod.rs","table/mod.rs","ui_layout.rs","theme.rs"].includes(file)&&
      /\. spacing_mut \( \) \. scroll\b/.test(v.join(" ")))
    hits.push({line:1,rule:"direct scrollbar style override; choose a common scroll role"});
  // Migrated record editor and workbook menu roles are owned by popup.
  // Limit the assertions to the migrated functions, not all screen layout.
  const code=v.join(" ");
  if(file==="product_excel_ui.rs"&&(!code.includes("ManagementMenuRole :: Workbook")||
      /menu \. (?:set_min_width|set_max_width|spacing_mut) \(/.test(code)))
    hits.push({line:1,rule:"workbook menu must use the shared popup role"});
  if(file==="product_manager.rs"&&/\b(?:group|advanced) \. spacing_mut \( \) \. item_spacing \. y/.test(code))
    hits.push({line:1,rule:"product detail group spacing belongs to popup"});
  // These migrated profiles must not regress to local spacing literals.
  const spacingOwners=new Set(["freight_manager.rs","order_history_manager.rs",
    "daily_settlement_manager.rs","settings_view.rs","automatic_message_manager.rs",
    "product_manager.rs","excel_manager.rs","main.rs","workflow_board_ui.rs",
    "client_manager.rs","item_editor.rs","notification_center.rs","manual_workspace.rs","category_manager.rs"]);
  if(spacingOwners.has(file)&&/\. spacing_mut \( \) \. (?:item_spacing|interact_size)\b/.test(code))
    hits.push({line:1,rule:"local spacing override in migrated management screen"});
  if(file==="category_dropdown.rs"&&/menu \. (?:set_min_width|set_max_width|set_width|spacing_mut) \(/.test(code))
    hits.push({line:1,rule:"category explorer menu geometry belongs to category_tree"});
  if(file==="daily_settlement_manager.rs"&&(!code.includes("card :: management_summary_card_with_role_and_state (")||
      code.includes("FREIGHT_SUMMARY_NUMBER_LINE_HEIGHT")))
    hits.push({line:1,rule:"settlement KPI geometry belongs to shared summary card"});
  // The freight migration is explicit: don't allow a screen to swap the
  // typed wrappers back to the old raw callback APIs.
  if(file==="freight_manager.rs"){
    const count=name=>v.filter((x,i)=>x===name&&v[i+1]==="("&&v[i-1]!=="fn").length;
    if(count("modal_form_stack")<1||count("editable_cell_hit")<2)
      hits.push({line:1,rule:"freight managed form/cell entry missing"});
    if(count("show_menu")>0)
      hits.push({line:1,rule:"freight raw menu bypass; use show_management_menu"});
  }
  return hits;
}
function managedLayoutSelfTest(){
  const audit=s=>auditManagedLayout(s,"screen.rs");
  assert.equal(audit("fn show(){modal_form_stack(ui,|form|{form.section(title,|ui|{ui.label(x);});});}").length,0);
  assert.equal(audit("fn show(){modal_form_stack(ui,|form|{form.section(title,|ui|{ui.spacing_mut().item_spacing.y=2.0;});});}").length,1);
  assert.equal(audit("fn show(){show_management_menu(a,b,c,|menu|{menu.set_min_width(300.0);});}").length,1);
  assert.equal(audit("fn show(){modal_form_stack(ui,|form|{form.compact_group(|ui|{ui.add_space(4.0);});});}").length,1);
  assert.equal(audit("fn show(){modal_form_stack(ui,|form|{form.named_text_field(a,b,c,d);});ui.add_space(4.0);}").length,0);
  assert.equal(audit("fn show(){modal_form_stack(ui,|form|{/* ui.add_space(4.0); */form.named_text_field(a,b,c,d);});}").length,0);
  assert.equal(auditManagedLayout("fn show(){show_menu(a,b,c);}","freight_manager.rs").length,2);
  assert.equal(audit("fn show(){ui.spacing_mut().scroll=custom;}").length,1);
  assert.equal(audit("fn show(){crate::scrollbar::apply_management_scroll_role(ui,role);}").length,0);
  assert.equal(audit("fn show(){modal_form_stack::<R>(ui,|form|{form.section(title,|ui|{ui.add_space(4.0);});});}").length,1);
  const variant="fn show(){table::product_variant_cell(row,id,cells[1],row_clip,true,|ui,w|{dropdown::management_dropdown(ui,label,w,true,|menu|{});});}";
  assert.equal(audit(variant).length,0);
  assert.equal(audit(variant.replace("dropdown::","ui.apply_shared_width(policy,w);dropdown::")).length,1);
  assert.equal(audit(variant.replace("dropdown::","Ui::set_width(ui,w);dropdown::")).length,1);
  assert.equal(audit(variant.replace("dropdown::","ui.restrict_shared_clip(rect);dropdown::")).length,1);
  assert.equal(audit(variant.replace("dropdown::","ui.scope_builder(builder,|child|{});dropdown::")).length,1);
  assert.equal(audit(variant.replace("dropdown::","ui.spacing_mut().item_spacing.x=2.0;dropdown::")).length,1);
  assert.equal(audit(variant.replace("dropdown::","/* ui.add_space(4.0); */ dropdown::")).length,0);
  const history="fn draw_line(){table::history_order_action_cell(ui,id,columns[6],area,|actions|{crate::ui_layout::apply_spacing_role(actions,crate::ui_layout::SpacingRole::Toolbar);});}";
  assert.equal(auditManagedLayout(history,"order_history_manager.rs").length,0);
  assert.equal(auditManagedLayout(history.replace("SpacingRole::Toolbar","SpacingRole::ToolbarInput"),"order_history_manager.rs").length,1);
  assert.equal(auditManagedLayout(history.replace("});}","crate::ui_layout::apply_spacing_role(actions,crate::ui_layout::SpacingRole::Toolbar);});}"),"order_history_manager.rs").length,1);
  assert.equal(auditManagedLayout("fn product_variant_cell(){ui.spacing_mut().item_spacing.x=2.0;}","table/mod.rs").length,0);
}


 // Interaction highlighting is a paint policy, not a screen-local palette.
 // Exact owner contracts prevent replacing a shared call with a local painter
 // even when the wrapper or the call elsewhere in the file remains intact.
const highlightContracts = {
  "main.rs":{"<root>":{"mod highlight ;":1,"mod highlight_native ;":1}},
  "theme.rs":{"install":{"highlight_native :: native_widgets (":1}},
  "ui_primitives.rs":{
    "date_navigation_segmented_surface_with_state":{"highlight :: prioritized_stroke (":1,"highlight :: paint_parts (":1,"highlight :: segment_outline_rect (":1}},
  "floating_notice.rs":{"show":{"highlight :: action_hover (":1}},
  "button/mod.rs":{
    "paint_button_hover":{"highlight :: action_hover (":1},
    "action_with_palette":{"highlight :: action_widget (":1,"highlight :: button_geometry (":1},
    "workflow_fixed_action":{"highlight :: fixed_action_surface (":1},
    "bordered_choice":{"highlight :: action_widget (":1},
    "calendar_day":{"highlight :: calendar_widget (":1}},
  "table/mod.rs":{
    "reception_item_row_layout":{"highlight :: item_cell_rect (":1},
    "management_master_header_sort_hover":{"highlight :: paint (":1},
    "paint_management_row_surface":{"highlight :: paint_fill (":2},
    "paint_management_row_edge":{"highlight :: paint_outline (":1}},
  "manual_workspace.rs":{
    "paint_manual_assignment_recommendation":{"highlight :: paint (":1},
    "paint_manual_source_drag_preview":{"highlight :: paint_parts (":2}},
  "category_tree/mod.rs":{"category_tree_row":{"highlight :: paint (":1}},
  "composite_client.rs":{"message_chooser_row":{"highlight :: paint_fill (":1}},
  "checkbox/mod.rs":{"checkbox":{"highlight :: checked_checkbox (":1}},
  "dropdown/mod.rs":{"management_dropdown_option_palette":{"highlight :: dropdown_options (":1},
    "management_dropdown_trigger_inner":{"highlight :: action_widget (":1}},
  "composite_workflow.rs":{"workflow_shipment_row":{"highlight :: paint_parts (":1}},
  "composite_reception.rs":{
    "reception_recipient_emphasis":{"highlight :: field_background (":1},
    "reception_item_row_inner":{"highlight :: field_background (":1,"highlight :: field_outline (":1}},
  "input/mod.rs":{
    "reception_recipient_inline_cell_editor":{"highlight :: field_background (":1,"highlight :: field_outline (":1},
    "reception_money_editor_at_rect":{"highlight :: field_background (":1,"highlight :: field_outline (":1},
    "reception_freight_money_readonly":{"highlight :: field_background (":1,"highlight :: field_outline (":1}},
  "source_highlight.rs":{
    "block_shapes_with_states":{"highlight :: fill_shape (":1,"highlight :: outline_shape (":2},
    "compact_block_rect":{"highlight :: source_block_rect (":1},
    "separate_touching_blocks":{"highlight :: separate_source_blocks (":1},
    "source_focused_block_rect":{"highlight :: focused_source_rect (":1}},
  "one_touch.rs":{
    "value_rect":{"highlight :: value_rect (":1},
    "background_shape":{"highlight :: fill_shape (":1},
    "outline_shape":{"highlight :: outline_shape (":1},
    "background":{"highlight :: paint_fill (":1},
    "outline":{"highlight :: paint_outline (":1},
    },
};
// Explicit interaction tokens used by paint/style methods, not ordinary
// status glyphs, static frames, text coloring, or hit-test geometry.
const interactionInk=/^(?:BUTTON_HOVER(?:_.*)?|TABLE_SORT_HOVER_TINT|MANUAL_ASSIGNMENT(?:_.*)?|LINKED_PREVIEW_(?:BG|BORDER|BORDER_WIDTH)|ONE_TOUCH_(?:BG|BORDER|BORDER_WIDTH|TINT)|REQUIRED_INPUT_(?:TINT|BORDER|STROKE_WIDTH)|ACTIVE_(?:FILL|BORDER|BORDER_WIDTH)|CATALOG_TREE_SELECTED_(?:BG|BORDER)|MANAGEMENT_DROPDOWN_(?:HOVER_BG|SELECTED_BG)|CHECKBOX_CHECKED_BG|SELECTION|SELECTED_ORDER|ORANGE_EMPHASIS_BG)$/;
const highlightPaintMethods=new Set(["rect_filled","rect_stroke","rect","paint_bordered_surface","paint_surface_outline"]);
const nativeStateFields=new Set(["bg_fill","weak_bg_fill","bg_stroke","fg_stroke","expansion"]);
// Native calendar selection is still constructed by the owning button;
// it is not a second pointer-hover renderer. Static theme installation
// owns the two noninteractive/idle widget states.
const directPaintExceptions=new Map([
  // No broad file exemptions: exact call + count for reviewed non-hover art.
]);
export function auditHighlight(source,file,requireCalls=false){
  if(file==="highlight/mod.rs"||file==="highlight/native.rs")return [];
  if(/(?:^|\/)(?:regression_tests|tests)\.rs$/.test(file)||file==="ui_regressions.rs")return [];
  const tokens=productionTokens(source),v=tokens.map(t=>t.v),hits=[],counts=new Map(),used=new Map();
  const code=v.join(" ");
  const rules=highlightContracts[file]||{};
  let fn="<root>";
  const flag=(i,rule)=>hits.push({line:tokens[i]?.line??1,rule:fn+": "+rule});
  const matchAt=(i,p)=>v.slice(i,i+p.split(" ").length).join(" ")===p;
  const endCall=open=>{
    let depth=0;
    for(let j=open;j<v.length;j++){
      if(v[j]==="(")depth++;
      else if(v[j]===")"&&--depth===0)return j;
    }
    return v.length-1;
  };
  for(let i=0;i<v.length;i++){
    if(v[i]==="fn"&&/^[A-Za-z_]\w*$/.test(v[i+1]??""))fn=v[i+1];
    for(const pattern of Object.keys(rules[fn]||{})){
      if(matchAt(i,pattern)){
        const key=fn+":"+pattern;
        counts.set(key,(counts.get(key)||0)+1);
      }
    }
    // The closed Rust Geometry enum rejects numeric and CornerRadius
    // arguments at compile time. This lexical gate also diagnoses raw
    // numeric/theme/constructor paths before compilation.
    const geomArg={
      paint:2,paint_parts:2,paint_fill:2,paint_outline:2,
      fill_shape:1,outline_shape:1,action_hover:2,fixed_action_surface:2
    };
    if(v[i]==="highlight"&&v[i+1]==="::"&&Object.hasOwn(geomArg,v[i+2])&&v[i+3]==="("){
      const args=[];let part=[],depth=0;
      for(let k=i+4;k<endCall(i+3);k++){
        const t=v[k];
        if(t===","&&depth===0){args.push(part);part=[];continue;}
        if(["(","[","{"].includes(t))depth++;
        else if([")","]","}"].includes(t))depth--;
        part.push(t);
      }
      args.push(part);
      const geom=(args[geomArg[v[i+2]]]||[]).join(" ");
      if(!/^(?:(?:crate :: )?highlight :: )?Geometry :: (?:Control|Navigation|Compact|Source|Shipment|TableRow|SortHeader|DateLeading|DateMiddle|DateTrailing|QuantityUp|QuantityDown|CountDecrease|CountIncrease)$/.test(geom)
          &&geom!=="geometry")
        flag(i,"highlight geometry must be an approved semantic Geometry, not a local radius");
    }
    if(nativeStateFields.has(v[i])&&v[i+1]==="="&&v[i-1]==="."){
      const context=v.slice(Math.max(0,i-12),i).join(" ");
      if(/\b(?:hovered|active|open|selection)\b/.test(context))
        flag(i,"local native highlight style; use highlight module");
    }
    // Single-frame button renderers must not regain a post-widget overlay,
    // even via an existing shared wrapper or locally aliased paint color.
    if((file==="main.rs"||file==="composite_reception.rs")&&
       (matchAt(i,"one_touch :: mark (")||matchAt(i,"input :: paint_required_input ("))){
      flag(i,"post-render highlight overlay; supply semantic state before rendering");continue;
    }
    const singleFrame=(file==="button/mod.rs"&&["action_with_palette","workflow_fixed_action","bordered_choice","calendar_day"].includes(fn))||
      (file==="dropdown/mod.rs"&&fn==="management_dropdown_trigger_inner");
    if(singleFrame&&v[i+1]==="("&&
       ["paint_button_hover","paint_button_hover_corners","paint_action_hover_corners","paint_action_hover_surface","action_hover","rect_filled","rect_stroke"].includes(v[i])){
      flag(i,"duplicate button frame; use single shared action surface");continue;
    }
    if(!highlightPaintMethods.has(v[i])||v[i+1]!=="("||![".","::"].includes(v[i-1]))continue;
    const end=endCall(i+1),args=v.slice(i+2,end);
    const explicit=args.some(t=>interactionInk.test(t)||["hover_palette","selected_palette","required_input_palette","drop_target_tint","management_option_fill","one_touch_palette","linked_preview_palette"].includes(t));
    // For a migrated wrapper, disallow raw repainting even when the local
    // color is aliased. Chooser's ordinary idle panel is the only normal
    // background retained in those wrappers.
    const migrated=Boolean(rules[fn])&&[
      "management_master_header_sort_hover","paint_management_row_surface",
      "paint_manual_assignment_recommendation","paint_manual_source_drag_preview",
      "paint_active_background","paint_active_outline","block_shapes_with_states",
      "background_shape","outline_shape","background","outline","mark",
      "paint_required_input","paint_action_hover_corners",
      "paint_action_hover_surface","category_tree_row","message_chooser_row",
      "workflow_group_card"
    ].includes(fn);
    // Adjacent hover conditions also catch common local-color aliases.
    const preceding=v.slice(Math.max(0,i-18),i).join(" ");
    const localHover=/\b(?:hovered|hovering|is_hovered|pointer_hovered)\b/.test(preceding)&&
      /\b(?:if|else|match)\b/.test(preceding);
    if(!explicit&&!migrated&&!localHover)continue;
    const fingerprint=v.slice(i,end+1).join(" ");
    const key=file+":"+fn+":"+fingerprint;
    const n=(used.get(key)||0)+1;used.set(key,n);
    if(n<=(directPaintExceptions.get(key)||0))continue;
    flag(i,"raw highlight paint "+v[i]+"; use highlight::paint/paint_parts");
  }
  if(requireCalls){
    for(const [scope,patterns] of Object.entries(rules)){
      for(const [pattern,wanted] of Object.entries(patterns)){
        // Module declarations are top-level, before production functions.
        const found=counts.get(scope+":"+pattern)||0;
        if(found!==wanted)hits.push({line:1,rule:scope+": expected "+wanted+" shared highlight call(s) "+pattern+", found "+found});
      }
    }
  }
  return hits;
}
function highlightSelfTest(){
  const audit=(s,f="screen.rs",required=false)=>auditHighlight(s,f,required);
  assert.equal(audit("fn show(){painter.rect_filled(r,0.0,theme::BUTTON_HOVER_TINT);}").length,1);
  assert.equal(audit("fn show(){painter.rect_filled(r,0.0,theme::hover_palette().overlay);}").length,1);
  assert.equal(audit("fn show(){painter.rect_filled(r,0.0,theme::selected_palette().fill);}").length,1);
  assert.equal(audit("fn show(){painter.rect_stroke(r,0.0,Stroke::new(2.0,theme::SELECTION),StrokeKind::Inside);}").length,1);
  assert.equal(audit("fn show(){if hovered{painter.rect_filled(r,0.0,local_color);}}").length,1);
  assert.equal(audit("fn show(){ui.visuals_mut().widgets.hovered.bg_fill=local;}").length,1);
  assert.equal(audit("fn show(){painter.rect_filled(r,0.0,theme::PANEL);}").length,0);
  assert.equal(audit("fn show(){crate::highlight::paint(ui,r,crate::highlight::Geometry::TableRow,Role::Hover);}").length,0);
  assert.equal(audit("fn show(){crate::highlight::paint(ui,r,0.0,Role::Hover);}").length,1);
  assert.equal(audit("fn show(){crate::highlight::paint_outline(p,r,theme::CONTROL_RADIUS,role);}").length,1);
  assert.equal(audit("fn show(){crate::highlight::fill_shape(r,CornerRadius::same(3),fill);}").length,1);
  assert.equal(audit("fn show(){crate::highlight::paint_parts(p,r,geometry,fill,stroke);}").length,0);
  assert.equal(audit("/* painter.rect_filled(r,0.0,theme::BUTTON_HOVER_TINT); */ fn show(){}").length,0);
  assert.equal(audit("#[cfg(test)] mod tests {fn x(){painter.rect_filled(r,0.0,theme::BUTTON_HOVER_TINT);}}").length,0);
  assert.equal(audit("fn management_master_header_sort_hover(){painter.rect_filled(r,0.0,local);}","table/mod.rs").length,1);
  assert.equal(audit("fn management_dropdown_option_palette(){crate::highlight::dropdown_options(ui);} fn management_dropdown_trigger_inner(){crate::highlight::action_widget(ui,fill,stroke,false);}","dropdown/mod.rs",true).length,0);
  assert.equal(audit("fn management_dropdown_option_palette(){} fn other(){crate::highlight::dropdown_options(ui);} fn management_dropdown_trigger_inner(){crate::highlight::action_widget(ui,fill,stroke,false);}","dropdown/mod.rs",true).length,1);
  assert.equal(audit("fn management_dropdown_option_palette(){crate::highlight::dropdown_options(ui);crate::highlight::dropdown_options(ui);} fn management_dropdown_trigger_inner(){crate::highlight::action_widget(ui,fill,stroke,false);}","dropdown/mod.rs",true).length,1);
  assert.equal(audit("fn action_with_palette(){crate::highlight::action_widget(ui,fill,stroke,false);paint_button_hover(ui,r,6.0);}","button/mod.rs").length,1);
  assert.equal(audit("fn workflow_fixed_action(){crate::highlight::fixed_action_surface(ui,r,crate::highlight::Geometry::Navigation,fill,stroke,false,true);painter.rect_stroke(r,6,local,kind);}","button/mod.rs").length,1);
  assert.equal(audit("fn management_dropdown_trigger_inner(){crate::highlight::action_widget(ui,fill,stroke,false);paint_button_hover(ui,r,6.0);}","dropdown/mod.rs").length,1);
  assert.equal(audit("fn show(){crate::one_touch::mark(ui,r);}","main.rs").length,1);
  assert.equal(audit("fn show(){crate::input::paint_required_input(ui,r);}","composite_reception.rs").length,1);
  assert.equal(audit("fn show(){crate::button::action_with_emphasis(ui,label,role,true,emphasis);}","main.rs").length,0);
  console.log("EGUI_HIGHLIGHT_SELFTEST_PASS",24);
}


// Base colors are policy. Business-specific named tokens retain their
// existing independent ownership contracts.
const baseColorTokens=new Set(["TEXT","SECONDARY","MUTED","INPUT","PANEL","RAISED",
  "BORDER","DIVIDER","CANVAS","DISABLED_ACTION_TEXT","SELECTION","PLACEHOLDER_TEXT"]);
const basePaletteOwners=new Set(["theme.rs","typography.rs","highlight/mod.rs"]);
export function auditColorOwnership(source,file){
  if(source.startsWith("#![cfg(test)]")||/(?:^|\/)(?:regression_tests|tests)\.rs$/.test(file)
     ||["ui_regressions.rs","ui_test_support.rs","test_workspace_init.rs"].includes(file))return [];
  const tokens=productionTokens(source),v=tokens.map(t=>t.v),hits=[];
  let fn="<root>";
  const flag=(i,rule)=>hits.push({line:tokens[i].line,rule:fn+": "+rule});
  for(let i=0;i<v.length;i++){
    if(v[i]==="fn"&&/^[A-Za-z_]\w*$/.test(v[i+1]??""))fn=v[i+1];
    if(!basePaletteOwners.has(file)&&baseColorTokens.has(v[i]))
      flag(i,"direct base color "+v[i]+"; use text_ink/icon_ink/surface_palette/border_ink");
    if(v[i]==="Color32"&&v[i+1]==="::"&&
      (/^from_/.test(v[i+2]??"")||["WHITE","BLACK","GRAY","LIGHT_GRAY","DARK_GRAY","RED","GREEN","BLUE","YELLOW","GOLD","BROWN","KHAKI","LIGHT_BLUE","LIGHT_GREEN","LIGHT_RED"].includes(v[i+2]))){
      if(file==="theme.rs"||(file==="highlight/mod.rs"&&fn==="composite_opaque"&&v[i+2]==="from_rgb"))continue;
      flag(i,"direct Color32 palette construction; use a semantic theme role");
    }
  }
  return hits;
}
function colorOwnershipSelfTest(){
  const audit=(s,f="screen.rs")=>auditColorOwnership(s,f);
  assert.equal(audit("fn x(){let ink=theme::TEXT;}").length,1);
  assert.equal(audit("use crate::theme::{TEXT as INK}; fn x(){let ink=INK;}").length,1);
  assert.equal(audit("use crate::theme::*; fn x(){let ink=SECONDARY;}").length,1);
  assert.equal(audit("fn x(){let ink=Color32::from_gray(99);}").length,1);
  assert.equal(audit("fn x(){let ink=Color32::WHITE;}").length,1);
  assert.equal(audit("fn x(){let ink=theme::text_ink(theme::TextRole::Value,theme::TextState::Normal);}").length,0);
  assert.equal(audit("fn x(){let ink=theme::image_tint();}").length,0);
  assert.equal(audit("fn x(){let ink=theme::CLIENT_TIER_WHOLESALE_BG;}").length,0);
  assert.equal(audit("fn x(){let ink=Color32::TRANSPARENT;}").length,0);
  assert.equal(audit("// theme::TEXT\nfn x(){let message=\"theme::TEXT\";}").length,0);
  assert.equal(audit("#[cfg(test)] mod tests {fn x(){let ink=Color32::WHITE;}}").length,0);
  assert.equal(audit("fn composite_opaque(){Color32::from_rgb(r,g,b);}","highlight/mod.rs").length,0);
  assert.equal(audit("fn other(){Color32::from_rgb(r,g,b);}","highlight/mod.rs").length,1);
  console.log("EGUI_COLOR_OWNERSHIP_SELFTEST_PASS",13);
}

// Lock reviewed private implementation boundaries, independently of caller counts.
// A test-only declaration disappears from productionTokens by design.
const internalUiFunctions={
  "input/mod.rs":["reception_recipient_text_edit"],
  "ui_layout.rs":["reception_items_body","paint_dock_axis_line","reception_fixed_viewport","toolbar_slot"],
  "ui_layout/geometry.rs":["aligned_extent","aligned_allocation_size"],
  "checkbox/mod.rs":["management_table_checkbox_rect","compact_group","compact_choice_column_metrics","compact_choice_wrapped_row_height","compact_choice_placement"],
  "scrollbar/mod.rs":["management_single_list_scroll_height_geometry","management_scroll_style","fixed_native_viewport"],
  "highlight/mod.rs":["action_surface"],
  "card/mod.rs":["workflow_group_card_frame"],
  "account_fields.rs":["edit"],
  "settings_registry.rs":["title","add_label","max_width","action_width","action_order","caption","button_role","measured_action_width","action"],
  "table/mod.rs":["management_data_content","group_product_preview","paint_management_text_cell",
    "paint_management_text_cell_with_state","paint_management_status_cell","paint_editable_cell_text",
    "reception_item_columns","reception_item_text_clip","shipment_detail_content","control_cell"],
  "composite_workflow.rs":["workflow_compact_money","workflow_compact_summary","workflow_idle_caption",
    "compact_band_height","workflow_compact_band_rects","workflow_row_content","workflow_cell","workflow_control_rect",
    "workflow_title_fit","workflow_signal_palette","workflow_signals","workflow_menu","workflow_primary_at","primary_release_inside"],
  "ui_primitives.rs":["overflow_tooltip_needed"],
};
const internalUiConstants={
  "checkbox/mod.rs":["COMPACT_CHOICE_ROW_HEIGHT","COMPACT_CHOICE_ROW_GAP","COMPACT_CHOICE_COLUMN_MIN_WIDTH","COMPACT_CHOICE_COLUMN_GAP"],
  "table/mod.rs":["DETAIL_ACTIONS_GAP","DETAIL_ACTIONS_WIDTH","DETAIL_RIGHT_INSET","DETAIL_BLOCK_HEIGHT","DETAIL_GROUP_GAP"],
};
// Only the reviewed A-C/D private boundaries get the additional path lock;
// generic names in older private lists may be valid in unrelated modules.
const lockedPrivatePaths={
  "input/mod.rs":internalUiFunctions["input/mod.rs"],
  "checkbox/mod.rs":[...internalUiFunctions["checkbox/mod.rs"],...internalUiConstants["checkbox/mod.rs"]],
  "table/mod.rs":["paint_management_text_cell","paint_management_text_cell_with_state",
    "paint_management_status_cell","paint_editable_cell_text","reception_item_columns",
    "reception_item_text_clip","shipment_detail_content","control_cell",...internalUiConstants["table/mod.rs"]],
  "ui_layout.rs":["toolbar_slot"],
  "composite_workflow.rs":internalUiFunctions["composite_workflow.rs"],
};
const retiredProductionUiFunctions={
  "typography.rs":["management_table_cell_color","freight_summary_large_number_galley","numeric_editor_font"],
  "ui_primitives.rs":["paint_selection_outline","paint_action_hover_corners","paint_action_hover_surface"],
  "button/mod.rs":["paint_button_hover_corners"],
  "status_notice/mod.rs":["reception_review_status","reception_preview_status"],
  "highlight/mod.rs":["light_button"],
  "card/mod.rs":["management_summary_card_with_role"],
  "input/mod.rs":["paint_required_input","reception_recipient_text_edit_for_test"],
  "one_touch.rs":["mark"],
  "source_highlight.rs":["paint_active_background"],
};
// Removed forwarding routes cannot be recreated or called by new screens.
function forwardingContractViolations(source,file){
  const code=productionTokens(source).map(t=>t.v).join(" ");
  const hits=[];
  const paths=[
    /\b(?:card|ui_primitives) :: (?:CardWidthPolicy|UiWidthPolicyExt|apply_width_policy)\b/,
    /\bui_layout :: (?:aligned_rect|AlignedUiBuilderExt|SharedAllocationExt|SharedUiClipExt|SharedPainterClipExt|set_fixed_height|reserve_min_height|reserve_min_size)\b/,
    /\bui_primitives :: (?:button_hover_palette|highlight_painter|paint_action_hover_corners|paint_action_hover_surface)\b/,
    /\btypography :: numeric_editor_font\b/,
    /\bbutton :: paint_button_hover_corners\b/,
  ];
  for(const path of paths)if(path.test(code))hits.push("obsolete forwarding route: "+code.match(path)[0]);
  if(!testOnlyUiFile(file)){
    const imports=code.match(/\b(?:pub(?: \( [^)]* \))? )?use [^;]+;/g)||[];
    for(const [owner,names] of Object.entries(lockedPrivatePaths)){
      const module=dependencyOwner(owner);
      for(const name of names){
        const direct=new RegExp("\\b"+module+" :: "+name+"\\b");
        // Named imports (including grouped imports and aliases) cannot
        // reopen a private boundary. Rust also rejects private re-exports.
        const mentions=entry=>new RegExp("\\b"+name+"\\b").test(entry);
        const fromOwner=entry=>new RegExp("\\b"+module+"\\b").test(entry);
        if(file!==owner&&(direct.test(code)||imports.some(entry=>mentions(entry)&&fromOwner(entry))))
          hits.push("private UI owner path: "+module+"::"+name);
        else if(file===owner&&imports.some(entry=>entry.startsWith("pub ")&&mentions(entry)))
          hits.push("private UI implementation must not be re-exported: "+name);
      }
    }
  }
  if(["excel_manager.rs","daily_settlement_manager.rs","product_manager.rs","freight_manager.rs"].includes(file)&&
    /\b(?:paint_management_text_cell(?:_with_state)?|paint_management_status_cell|management_data_content)\b/.test(code))
    hits.push("management data geometry belongs to the full-cell table entry");
  if(file==="freight_manager.rs"&&/\b(?:freight_assignment_text|freight_rate_cell|history_cell|group_product_preview|fit_category_path)\b/.test(code))
    hits.push("freight text and preview geometry belongs to the full-cell table entry");
  if(file==="order_history_manager.rs"&&/\b(?:history_detail_block_rect|history_detail_actions_rect|history_detail_cells|history_text_overflow|paint_detail_products|paint_text_with_state|paint_center|paint_caption|paint_table_galley)\b/.test(code))
    hits.push("history text and detail geometry belongs to the table owner");
  if(file==="composite_reception.rs"&&/\b(?:reception_item_columns|reception_item_text_clip|item_cell_rect|paint_editable_cell_text|cached_reception_product|reception_compact_quantity|reception_pending_money_marker|text_clips)\b/.test(code))
    hits.push("reception item geometry belongs to the table owner");
  if(file==="freight_manager.rs"&&/\b(?:selector_rect|selector_builder|selector_clip|actions_rect|actions_clip|action_layout)\b/.test(code))
    hits.push("freight assignment control geometry belongs to the table owner");
  if(file==="workflow_board_ui.rs"&&/\b(?:price_ink|ship_galley|vat_galley|workflow_compact_money|workflow_compact_summary|workflow_idle_caption|workflow_compact_band_rects|workflow_row_content|workflow_cell|workflow_control_rect|workflow_title_fit|workflow_signal_palette|workflow_signals|workflow_menu|workflow_primary_at|primary_release_inside|compact_band_height)\b/.test(code))
    hits.push("workflow compact summary ink geometry belongs to the composite owner");
  if(file==="card/mod.rs"&&/\bpub(?: \( [^)]* \))? use crate :: ui_primitives :: \{[^}]*\b(?:CardWidthPolicy|UiWidthPolicyExt|apply_width_policy)\b/.test(code))
    hits.push("card must not re-export primitive width policy");
  if(["ui_layout.rs","ui_primitives.rs"].includes(file)&&/\bpub(?: \( [^)]* \))? use (?:crate :: ui_layout :: )?geometry ::/.test(code))
    hits.push("geometry policy must not be re-exported");
  if(file==="ui_primitives.rs"&&/\bpub(?: \( [^)]* \))? use crate :: highlight :: (?:button_hover_palette|painter)\b/.test(code))
    hits.push("UI primitives must not re-export highlight internals");
  return hits;
}
function forwardingContractSelfTest(){
  for(const name of lockedPrivatePaths["checkbox/mod.rs"]){
    assert.equal(forwardingContractViolations("use crate::checkbox::{"+name+" as raw};","screen.rs").length,1);
    assert.equal(forwardingContractViolations("pub(crate) use self::"+name+";","checkbox/mod.rs").length,1);
    assert.equal(forwardingContractViolations("fn render(){crate::checkbox::"+name+";}","screen.rs").length,1);
  }
  assert.equal(forwardingContractViolations("fn render(){form.compact_group(draw);}","popup/mod.rs").length,0);
  assert.equal(forwardingContractViolations("use crate::card::UiWidthPolicyExt;","screen.rs").length,1);
  assert.equal(forwardingContractViolations("use crate::ui_primitives::UiWidthPolicyExt;","screen.rs").length,1);
  assert.equal(forwardingContractViolations("use crate::ui_layout::SharedAllocationExt;","screen.rs").length,1);
  assert.equal(forwardingContractViolations("use crate::ui_layout::geometry::UiWidthPolicyExt;","screen.rs").length,0);
  assert.equal(forwardingContractViolations("pub(crate) use geometry::{aligned_rect};","ui_layout.rs").length,1);
  assert.equal(forwardingContractViolations("pub(crate) use crate::ui_primitives::{CardWidthPolicy,UiWidthPolicyExt,apply_width_policy};","card/mod.rs").length,1);
  assert.equal(forwardingContractViolations("pub(crate) use crate::highlight::painter as highlight_painter;","ui_primitives.rs").length,1);
  assert.equal(forwardingContractViolations("fn show(){crate::typography::numeric_editor_font();}","screen.rs").length,1);
  for(const [owner,module,helper] of [
    ["table/mod.rs","table","control_cell"],
    ["composite_workflow.rs","composite_workflow","workflow_compact_summary"]
  ]){
    assert.equal(forwardingContractViolations("pub(crate) use self::{"+helper+" as raw_cell};",owner).length,1);
    assert.equal(forwardingContractViolations("use crate::{"+module+"::{"+helper+" as raw_cell}};","screen.rs").length,1);
    assert.equal(forwardingContractViolations("fn render(){crate::"+module+"::"+helper+"::<R>();}","screen.rs").length,1);
    assert.equal(forwardingContractViolations("#[cfg(test)] pub(crate) use self::"+helper+";",owner).length,0);
    assert.equal(forwardingContractViolations('fn render(){let text="'+module+'::'+helper+'";}',"screen.rs").length,0);
  }
  assert.equal(forwardingContractViolations("pub(crate) use self::DETAIL_ACTIONS_GAP;","table/mod.rs").length,1);
  assert.equal(forwardingContractViolations("use crate::input::{reception_recipient_text_edit as raw};","screen.rs").length,1);
  assert.equal(forwardingContractViolations("pub(crate) use self::reception_recipient_text_edit;","input/mod.rs").length,1);
  assert.equal(forwardingContractViolations("fn render(){crate::input::reception_recipient_read_field(ui,value,width,phone,role,owns);}","screen.rs").length,0);
}
function visibilityContractViolations(source,file){
  const code=productionTokens(source).map(t=>t.v).join(" ");
  const hits=[];
  for(const name of internalUiFunctions[file]||[]){
    const exposed=new RegExp("\\bpub(?: \\( [^)]* \\))? (?:const |async |unsafe |extern |<literal> )*fn "+name+" (?:\\(|<)");
    // Removing a private helper is legal. Only its unauthorized exposure is forbidden.
    if(exposed.test(code))hits.push("internal UI implementation must stay private: "+name);
  }
  for(const name of internalUiConstants[file]||[]){
    if(new RegExp("\\bpub(?: \\( [^)]* \\))? const "+name+"\\b").test(code))
      hits.push("internal UI constant must stay private: "+name);
  }
  for(const name of retiredProductionUiFunctions[file]||[]){
    if(new RegExp("\\bfn "+name+" (?:\\(|<)").test(code))
      hits.push("retired/test-only UI function exposed to production: "+name);
  }
  return hits;
}
function visibilityContractSelfTest(){
  for(const name of internalUiFunctions["checkbox/mod.rs"]){
    for(const visibility of ["pub","pub(crate)","pub(super)","pub(in crate)"])
      assert.equal(visibilityContractViolations(visibility+" fn "+name+"(){}","checkbox/mod.rs").length,1);
    assert.equal(visibilityContractViolations("fn "+name+"(){}","checkbox/mod.rs").length,0);
  }
  for(const name of internalUiConstants["checkbox/mod.rs"]){
    assert.equal(visibilityContractViolations("pub(crate) const "+name+":f32=1.0;","checkbox/mod.rs").length,1);
    assert.equal(visibilityContractViolations("const "+name+":f32=1.0;","checkbox/mod.rs").length,0);
  }
  const source="fn management_table_checkbox_rect(){}";
  assert.equal(visibilityContractViolations(source,"checkbox/mod.rs").length,0);
  for(const visibility of ["pub","pub(crate)","pub(super)","pub(in crate)"])
    assert.equal(visibilityContractViolations(visibility+" "+source,"checkbox/mod.rs").length,1);
  assert.equal(visibilityContractViolations("","checkbox/mod.rs").length,0);
  assert.equal(visibilityContractViolations("pub fn management_table_cell_color(){}","typography.rs").length,1);
  assert.equal(visibilityContractViolations("#[cfg(test)] fn management_table_cell_color(){}","typography.rs").length,0);
  for(const visibility of ["pub","pub(crate)","pub(super)","pub(in crate)"]){
    assert.equal(visibilityContractViolations(visibility+" fn control_cell<R>(){}","table/mod.rs").length,1);
    assert.equal(visibilityContractViolations(visibility+" fn toolbar_slot<R>(){}","ui_layout.rs").length,1);
    assert.equal(visibilityContractViolations(visibility+" const DETAIL_ACTIONS_GAP:f32=8.0;","table/mod.rs").length,1);
  }
  assert.equal(visibilityContractViolations("fn control_cell<R>(){} const DETAIL_ACTIONS_GAP:f32=8.0;","table/mod.rs").length,0);
  assert.equal(visibilityContractViolations("#[cfg(test)] #[allow(dead_code)] pub(crate) fn control_cell<R>(){}","table/mod.rs").length,0);
  assert.equal(visibilityContractViolations("#[cfg(test)] pub(crate) const DETAIL_ACTIONS_GAP:f32=8.0;","table/mod.rs").length,0);
  assert.equal(visibilityContractViolations("pub(crate) fn r#control_cell<R>(){}","table/mod.rs").length,1);
  for(const visibility of ["pub","pub(crate)","pub(super)","pub(in crate)"])
    assert.equal(visibilityContractViolations(visibility+" fn reception_recipient_text_edit<T>(){}","input/mod.rs").length,1);
  assert.equal(visibilityContractViolations("fn reception_recipient_text_edit<T>(){}","input/mod.rs").length,0);
  assert.equal(visibilityContractViolations("pub(crate) fn reception_recipient_text_edit_for_test(){}","input/mod.rs").length,1);
  assert.equal(visibilityContractViolations("#[cfg(test)] pub(crate) fn reception_recipient_text_edit_for_test(){}","input/mod.rs").length,0);
}
function auditGlobImports(source){
  const tokens=tokenizeRust(source),v=tokens.map(t=>t.kind==="literal"?"<literal>":t.v),hits=[];
  const pairs=delimiterPairs(v);
  // Exempt only predicates which necessarily imply cfg(test), not any(test, windows).
  function requiresTest(start,end){
    if(end===start+1)return v[start]==="test";
    if(!["all","any"].includes(v[start])||v[start+1]!=="("||pairs.get(start+1)!==end-1)return false;
    const args=[];let a=start+2;
    for(let i=a;i<end-1;i++){
      if(pairs.has(i)){i=pairs.get(i);continue;}
      if(v[i]===","){args.push(requiresTest(a,i));a=i+1;}
    }
    if(a<end-1)args.push(requiresTest(a,end-1));
    return args.length>0&&(v[start]==="all"?args.some(Boolean):args.every(Boolean));
  }
  function testAttribute(open){
    const end=pairs.get(open);
    return end!==undefined&&v[open+1]==="cfg"&&v[open+2]==="("&&
      pairs.get(open+2)===end-1&&requiresTest(open+3,end-1);
  }
  // Inner file/module attributes gate the entire containing scope.
  const testScopes=[];
  for(let i=0;i<v.length;i++){
    if(v[i]==="#"&&v[i+1]==="!"&&v[i+2]==="["&&testAttribute(i+2)){
      let enclosing=-1;
      for(const [open,end] of pairs)if(v[open]==="{"&&open<i&&end>i&&open>enclosing)enclosing=open;
      if(enclosing<0)return [];
      testScopes.push([enclosing,pairs.get(enclosing)]);
    }
  }
  for(let i=0;i<v.length;i++){
    if(v[i]==="#"&&v[i+1]==="["&&pairs.has(i+1)){
      // Consume adjacent attributes, including allow/derive, before the item.
      let j=i,onlyTest=false,testFunction=false;
      while(v[j]==="#"&&v[j+1]==="["&&pairs.has(j+1)){
        onlyTest ||= testAttribute(j+1);
        testFunction ||= v[j+2]==="test"&&pairs.get(j+1)===j+3;
        j=pairs.get(j+1)+1;
      }
      if(onlyTest||testFunction){
        if(v[j]==="pub"){j++;if(v[j]==="("&&pairs.has(j))j=pairs.get(j)+1;}
        while(["async","unsafe","const","extern"].includes(v[j])){j++;if(v[j]==="<literal>")j++;}
        if(onlyTest&&v[j]==="use"){
          while(j<v.length&&v[j]!==";")j++;
          i=j;continue;
        }
        if((onlyTest&&["mod","fn","impl","struct","enum","trait"].includes(v[j]))||(testFunction&&v[j]==="fn")){
          for(;j<v.length&&v[j]!==";";j++){
            if(v[j]==="{"&&pairs.has(j)){j=pairs.get(j);break;}
            if(["(","["].includes(v[j])&&pairs.has(j))j=pairs.get(j);
          }
          i=j;continue;
        }
      }
    }
    if(testScopes.some(([start,end])=>i>start&&i<end))continue;
    // Rust 2024 precise capture syntax `use<'a>` is not an import.
    if(v[i]!=="use"||v[i+1]==="<")continue;
    for(let j=i+1;j<v.length&&v[j]!==";";j++){
      if(v[j]==="*"){
        hits.push({line:tokens[j].line,rule:"wildcard import prohibited in production Rust; import named items explicitly"});
        break;
      }
    }
  }
  return hits;
}
function globImportSelfTest(){
  const cases=[
    ["use crate::theme::*;",1],
    ["pub(crate) use crate::theme::*;",1],
    ["use crate::{theme::{*, TextRole}, popup};",1],
    ["fn f(){use Role::*;}",1],
    ["#[cfg(windows)] mod native{use super::*;}",1],
    ["use crate::theme::{TextRole, TextState};",0],
    ["// use a::*;\nfn f(){let x=2*3;let s=\"use a::*;\";}",0],
    ["fn f(){let x=*ptr;}",0],
    ["#[cfg(test)] mod tests{use super::*;}",0],
    ["#[test] fn unit(){use super::*;}",0],
    ["use crate::{theme::{\n*, TextRole}, popup};",1],
    ["#[allow(unused_imports)] #[cfg(test)] pub(crate) use crate::{a::*};",0],
    ["#[cfg(test)] #[allow(unused_imports)] use a::*; use b::*;",1],
    ["#![cfg(test)]\nuse a::*;",0],
    ["mod tests { #![cfg(test)] use a::*; } use b::*;",1],
    ["#[cfg(all(test, windows))] use a::*;",0],
    ["#[cfg(any(test, windows))] use a::*;",1],
    ["#[cfg(not(test))] use a::*;",1],
    ["fn f<'a>() -> impl Trait + use<'a> { value }",0],
    ["use a::*;\nuse b::*;",2],
  ];
  for(const [source,wanted] of cases)assert.equal(auditGlobImports(source).length,wanted,source);
  console.log("EGUI_GLOB_IMPORT_SELFTEST_PASS",cases.length);
}
// A shared divider call is insufficient: enforce the actual editor owner
// and the ordered group composition within its callback.
function auditSettingsSectionContracts(source,file,partial=false){
  const reviewed=["settings_view.rs","settings_layout.rs","popup/mod.rs"];
  if(!reviewed.includes(file)&&!source.includes("ModalSectionStack")&&!source.includes("modal_section_stack"))return [];
  const tokens=productionTokens(source),v=tokens.map(t=>t.v),code=tokens.map(t=>t.literal??t.v);
  const hits=[],flag=(i,rule)=>hits.push({line:tokens[i]?.line||1,rule:"settings section contract: "+rule});
  const expect=(values,pattern,count=1)=>{if(contractCount(values,pattern)!==count)flag(0,"owner requires "+pattern);};
  if(file==="popup/mod.rs"){
    try{
      const fields=contractRange(code,"pub(crate) struct ModalSectionStack<'a>","impl ModalSectionStack<'_>");
      if(fields.join(" ")!==contractValues("{form:ModalFormStack<'a>,flow:ModalSectionFlow,content_width:f32,animate_new_question:bool,}").join(" "))
        flag(0,"section stack fields must remain private");
      const body=contractRange(code,"impl ModalSectionStack<'_>","const MODAL_LABEL_GRID_TAG");
      const entry=contractRange(code,"pub(crate) fn modal_section_stack","pub(crate) fn modal_form_row_spacing");
      expect(body,"fn section",1);expect(body,"fn navigation_tabs",1);expect(body,"fn interview_question",1);expect(body,"fn interview_next",1);expect(body,"fn interview_topic_gap",0);expect(body,"fn set_interview_reveal",1);expect(body,"fn",5);expect(code,"ModalSectionStack",4);
      expect(body,"pub(crate) fn navigation_tabs(&mut self,labels:&[(&str,bool,bool)],reveal:Option<f32>)->Option<usize>{let tabs=self.form.ui.scope(|ui|crate::button::management_tabs(ui,labels,reveal));#[cfg(test)] crate::ui_test_support::record_component_geometry(\"modal navigation tabs\",tabs.response.rect,self.form.ui.clip_rect(),None);self.form.ui.add_space(MODAL_NAVIGATION_TAB_BODY_GAP);tabs.inner}");
      expect(body,"let content_width=self.content_width;");
      expect(body,"if self.flow.advance(){let _rule=self.form.ui.scope(|divider|{divider.apply_shared_width(crate::ui_layout::geometry::CardWidthPolicy::Fixed,content_width);ModalSectionFlow::rule(divider)}).inner;");
      expect(body,"self.form.compact_group(|group|{group.apply_shared_width(crate::ui_layout::geometry::CardWidthPolicy::Fixed,content_width);crate::ui_primitives::section_title(group,title);");
      expect(body,"ModalSectionFlow::rule(",1);expect(body,"section_divider(",0);
      expect(body,"apply_shared_width(",3);
      expect(body,"if self.flow.advance(){self.form.ui.add_space(theme::SPACE_12);}let width=self.content_width;");
      expect(body,'pub(crate) fn interview_next(&mut self,enabled:bool,show_leading:bool,leading:impl FnOnce(&mut Ui))->bool{let opacity=crate::ui_effects::interview_action_opacity(self.form.ui,"interview-next-reveal",enabled&&self.form.ui.is_enabled());if (!enabled&&!show_leading)||!self.form.ui.is_enabled(){return false;}self.form.ui.add_space(theme::SPACE_8);self.form.ui.shared_allocate_ui_with_layout(egui::vec2(self.content_width,theme::ACTION_STANDARD_HEIGHT),Layout::left_to_right(Align::Center),|ui|{ui.columns(2,|columns|{if show_leading{columns[0].with_layout(Layout::left_to_right(Align::Center),leading);}enabled&&columns[1].with_layout(Layout::right_to_left(Align::Center),|right|{crate::ui_effects::reveal_paint(right,|right|(crate::button::action(right,"다음",theme::ButtonRole::Progression,true).clicked(),opacity))}).inner})}).inner}');
      expect(body,"body.apply_shared_width(crate::ui_layout::geometry::CardWidthPolicy::Fixed,(width-20.0).max(1.0));contents(body)");
      expect(body,".corner_radius(MODAL_SECTION_RADIUS).fill(fill)");
      for(const forbidden of ["restrict_shared_clip","set_clip_rect","shrink2","set_width"])
        expect(body,forbidden+"(",0);
      expect(entry,'let bounds=form.available_rect_before_wrap();let right=grid.right;let content_width=(bounds.right().min(right)-bounds.left()).max(1.0);let result=contents(&mut ModalSectionStack{form:ModalFormStack{ui:form},flow:ModalSectionFlow::default(),content_width,animate_new_question:false});');
      expect(entry,"modal_master_controlled_spacing(form);");
      expect(code,"const FIXED_FORM_FRAME_RIGHT:f32=theme::SPACE_4-theme::FRAME_STROKE_WIDTH;");
      expect(code,"frame.inner_margin.right=FIXED_FORM_FRAME_RIGHT as i8;");
      expect(code,"let right_chrome_reserve=theme::MODAL_PANEL_PADDING_X-FIXED_FORM_FRAME_RIGHT;");
      expect(code,"let content_width=width+right_chrome_reserve;");
      expect(code,"let right=if self.right_chrome_reserve>0.0{0.0}else{theme::MODAL_MASTER_CONTENT_INSET};");
      expect(code,"line.spacing_mut().item_spacing.x=grid.as_ref().map_or(theme::SPACE_12,|grid|grid.gap);line.spacing_mut().interact_size.y=theme::INPUT_HEIGHT;");
      expect(code,"let label_rect=form_field_label_sized(line,label,width).rect;line.spacing_mut().item_spacing.x=theme::SPACE_8;let result=control(line);(result,label_rect,line.clip_rect())");
      if(!partial){
      expect(code,'const MODAL_LABEL_GRID_TAG:&str="asterism.modal.label_grid";');
      expect(code,"ui.stack().iter().find_map(|node|node.tags().get_downcast::<ModalGrid>(MODAL_LABEL_GRID_TAG).cloned())");
      expect(entry,'let grid=modal_label_grid(ui).expect("modal section stack requires a measured form");');
      expect(entry,"ui.scope(|form|{");
      expect(code,'let grid=modal_label_grid(ui).expect("modal grid row requires section stack");let width=grid.label_width;render_modal_labeled_row(ui,label,width,Some(grid),control)');
      expect(code,"let owner_width=grid.as_ref().map(|grid|grid.label_width);");
      expect(code,"let width=owner_width.unwrap_or_else(||label_width.min((line.available_width()-theme::SPACE_12-60.0).max(1.0)));");
      }
    }catch(error){flag(0,error.message);}
    return hits;
  }
  if(file==="settings_layout.rs"){
    expect(code,"ModalSectionStack",5);expect(code,"modal_section_stack",2);
    expect(code,"action_label_width",0);
    expect(code,"Self::Editor=>crate::popup::modal_grid_row(ui,label,control)");
    expect(code,"let minimum=detail_action_min_at(ctx,style).max(address).max(lookup);");
    expect(code,'input_action_controls(ui,"사업자등록번호",FieldRow::Editor,theme::SETTINGS_BUSINESS_IDENTITY_FIELD_WIDTH,InputAction::BusinessLookup,|line,width|{line.add_enabled_ui(editable,|line|crate::input::fixed_hyphen_field(line,number,width,crate::input::FixedHyphenPattern::BusinessNumber,required)).inner}).1');
    expect(code,"let height=transfer_body_height(ctx,area,width,role);");
    expect(code,"TransferRole::Sender=>((1,tabs),sender_field_sections(ctx,body_width,transfer_label_width(ctx,role)))");
    expect(code,"[(1,2.0*field+gap),(3,choice_height),target,identity,address,contact]");
    expect(code,"modal_editor_body_max_height(",0);
    expect(code,'let (field,button)=input_action_controls(ui,label,row,f32::INFINITY,InputAction::AddressSearch,|slot,width|crate::input::flexible_text_field_with_required(slot,value,width,"",required));');
    expect(code,'let (field,button)=input_action_controls(ui,"우편번호",row,theme::SETTINGS_SENDER_POSTCODE_WIDTH,InputAction::AddressSearch,|slot,width|crate::input::flexible_text_field(slot,value,width,""));');
    expect(code,"let stacked=input_action_is_stacked(line.available_width(),button_width);");
    expect(code,"line.with_layout(Layout::top_down(Align::Min),|column|draw(column,true)).inner");
    expect(code,"body.add_enabled_ui(enabled,|form|crate::popup::modal_section_stack(form,draw)).inner");
    // The closed command owner alone chooses labels, order and semantic roles.
    try{
      const owner=contractRange(code,"pub(crate) fn detail_actions","pub(crate) fn editor_sections");
      const start=owner.indexOf("{"),end=delimiterPairs(owner).get(start);
      const expected=contractValues(`{
        let action_min=detail_action_min(ui);
        let mut selected=None;
        for (action,label,caption,role,reason) in [
          (DetailAction::Transfer,"업무 연결","연결 정보 이전",theme::ButtonRole::Standard,transfer_reason.flatten()),
          (DetailAction::Toggle,"운영 관리",if active{"일시 중지"}else{"사용 재개"},theme::ButtonRole::Standard,toggle_reason),
          (DetailAction::Delete,"등록 관리","삭제",theme::ButtonRole::Danger,delete_reason),
        ]{
          if action==DetailAction::Transfer&&transfer_reason.is_none(){continue;}
          let response=crate::popup::modal_grid_row(ui,label,|line|{
            let width=line.available_width().min(theme::SETTINGS_DETAIL_ACTION_WIDTH).max(action_min);
            crate::button::action_with_min_width(line,caption,role,reason.is_none(),width)
          });
          if response.clicked(){selected=Some(action);}
          else if let Some(reason)=reason{let _=response.on_disabled_hover_text(reason);}
        }
        selected
      }`);
      if(start<0||end===undefined||owner.slice(start,end+1).join(" ")!==expected.join(" "))
        flag(0,"detail command owner must retain the approved native commands, optional transfer, order, roles and disabled reasons");
    }catch(error){flag(0,error.message);}
    // This small adapter alone owns the raw form Ui. Require its whole
    // composition, not just the presence of the approved calls.
    try{
      const adapter=contractRange(code,"pub(crate) fn editor_sections","pub(super) enum TransferRole");
      const start=adapter.indexOf("{"),end=delimiterPairs(adapter).get(start);
      expect(adapter,"enabled:bool,status_enabled:bool,state:&'a mut S,");
      if(start<0||end===undefined||adapter.slice(start,end+1).join(" ")!==contractValues(`{
    workspace.fixed_form_region(id,height,|body|{
        let content_width=body.available_width();
        let (status,ink)=body.add_enabled_ui(enabled,|form|{
            let minimum=editor_control_min(form);
            let preferred=editor_label_width(form.ctx(),id);
            crate::popup::measured_form_grid(form,preferred,minimum,|form|
                crate::popup::modal_section_stack(form,|sections|draw(sections,state)))
        }).inner;
        let paint_status=|slot:&mut Ui|{
            let _rect=crate::ui_layout::fixed_status_slot(slot,content_width,FORM_STATUS_LINE_HEIGHT,status,status,ink);
            #[cfg(test)]
            crate::ui_test_support::record_component_geometry("settings editor status",_rect,slot.clip_rect(),None);
        };
        if !status_enabled{body.add_enabled_ui(false,paint_status);}
        else{paint_status(body);}
    });
}`).join(" "))
        flag(0,"editor adapter must contain only the approved section and status composition");
    }catch(error){flag(0,error.message);}
    return hits;
  }
  if(file!=="settings_view.rs"){
    if(v.includes("ModalSectionStack")||v.includes("modal_section_stack"))flag(0,"unreviewed section stack consumer or extension");
    return hits;
  }
  if(!partial){expect(code,"ModalSectionStack",1);expect(code,"modal_section_stack",0);
    expect(code,"let height=settings_layout::dispatch_editor_body_height(ctx,area,width,original.is_some());");
    expect(code,"let height=settings_layout::business_editor_body_height(ctx,area,width,original.is_some());");
    expect(code,"let height=settings_layout::channel_editor_body_height(ctx,area,width);");
    expect(code,"let height=settings_layout::sender_editor_body_height(ctx,area,width,original.is_some());");
    expect(code,"modal_editor_body_max_height(",0);
  }
  const pairs=delimiterPairs(v),scopes=functionScopes(v,pairs),parents=[],active=[],fnBodies=new Map(),fnTokens=new Map();
  for(let i=0;i<v.length;i++){
    while(active.length&&pairs.get(active.at(-1))<=i)active.pop();
    parents[i]=active.at(-1);if(pairs.has(i))active.push(i);
    if(v[i]==="{"&&scopes[i]&&scopes[i]!==scopes[i-1])fnBodies.set(scopes[i],i);
    if(scopes[i]){
      if(!fnTokens.has(scopes[i]))fnTokens.set(scopes[i],[]);
      fnTokens.get(scopes[i]).push(i);
    }
  }
  const expected=new Map([
    ["show_dispatch_modal",{role:"dispatch",titles:["입출고지 정보","상세 관리"],sender:0}],
    ["show_business_modal",{role:"business",titles:["사업자 정보","추가 정보","기본 업무 설정","상세 관리"],sender:0}],
    ["show_channel_modal",{role:"channel",titles:["거래 형태", "parcel sender", "order source kind", "주문을 어디에서 받나요? (여러 개 선택 가능)", "이 경로로 받은 주문은 어떻게 등록하나요? (여러 개 선택 가능)", "상품 가격", "product VAT basis", "product VAT charge", "택배비", "freight VAT charge", "free parcel policy", "free parcel minimum", "입금 계좌" , "상품이 출고되는 장소를 선택합니다. (여러 개 선택 가능)", "default dispatch location", "고객에게 보낼 메시지에 어떤 이름을 넣을까요?", "route name"],sender:0}],
    ["sender_fields",{role:null,titles:["기본 정보","주소 정보","연락처 정보"],sender:0}],
    ["show_sender_modal",{role:"sender",titles:["상세 관리"],sender:2}]
  ]);
  const interviewQuestions=new Map([
    ["!editing&&interview_order_type(&modal.row).is_empty()","거래 형태"],
    ["!editing&&modal.parcel_sender_draft.is_none()","parcel sender"],
    ["!editing&&modal.intake_kind.is_empty()","order source kind"],
    ["!editing&&!modal.intake_committed","주문을 어디에서 받나요? (여러 개 선택 가능)"],
    ["!editing&&!modal.registration_committed","이 경로로 받은 주문은 어떻게 등록하나요? (여러 개 선택 가능)"],
    ["!editing&&modal.row[\"policy\"][\"pricing\"].is_null()","상품 가격"],
    ["!editing&&!modal.product_vat.input_answered()","product VAT basis"],
    ["!editing&&!modal.product_vat.ready()","product VAT charge"],
    ["!editing&&!modal.account_answered","입금 계좌"],
    ["!editing&&!modal.locations_committed","상품이 출고되는 장소를 선택합니다. (여러 개 선택 가능)"],
    ["!editing&&!modal.default_location_answered","default dispatch location"],
    ["!editing&&!modal.freight_vat.input_answered()","택배비"],
    ["!editing&&!modal.freight_vat.ready()","freight VAT charge"],
    ["!editing&&!modal.free_parcel_answered","free parcel policy"],
    ["!editing&&!channel_free_parcel_ready(modal)","free parcel minimum"],
    ["awaiting_customer_name","고객에게 보낼 메시지에 어떤 이름을 넣을까요?"],
    ['!editing&&field(&modal.row,"name").trim().is_empty()',"route name"],
  ].map(([condition,title])=>[contractValues(condition).join(" "),title]));
  const seen=new Map([...expected].map(([name])=>[name,{roots:[],titles:[],sender:0,transferRoots:[]}]));
  const isCall=i=>v[i+1]==="("&&pairs.has(i+1)&&v[i-1]!=="fn";
  const roots=[],sectionBodies=[];
  for(let i=0;i<v.length;i++){
    const scope=scopes[i],record=seen.get(scope);
    if(v[i]==="card_section"&&isCall(i)&&!["card","show_sender_settings"].includes(scope))
      flag(i,"card-only helper used outside cards");
    if(["section_divider","section_divider_symmetric","section_divider_with_top_gap","soft_divider","heading","card_heading"].includes(v[i])&&isCall(i)&&scope!=="card_section")
      flag(i,"direct heading/divider outside card owner");
    if(v[i]==="fixed_form_region"&&isCall(i))flag(i,"settings editor must use restricted editor_sections");
    if(v[i]==="editor_sections"&&isCall(i)){
      const expectedRole=expected.get(scope)?.role;
      const open=i+1,end=pairs.get(open),root=v.indexOf("{",open);
      if(!record||!expectedRole||v.slice(i-6,i).join(" ")!=="| workspace | { settings_layout ::"||
          code.slice(i+2,root).join(" ")!==contractValues(
            'workspace,"'+expectedRole+'-editor-body",height,'+
            (expectedRole==="channel"?"true":"!busy")+","+
            (expectedRole==="sender"?"!busy":"true")+",&mut modal,|sections,modal|").join(" ")||
          pairs.get(root)>=end){
        flag(i,"editor must enter its reviewed private section callback");continue;
      }
      record.roots.push(root);roots.push([root+1,pairs.get(root)]);
    }
    if(["show_business_modal","show_channel_modal","show_dispatch_modal","show_sender_modal","show_account_transfer","sender_fields"].includes(scope)
       &&["modal_labeled_row","modal_labeled_row_with_width","MODAL_FORM_LABEL_WIDTH","MODAL_FORM_WIDE_LABEL_WIDTH","CompactPage","WidePage"].includes(v[i]))
      flag(i,"editor/transfer may not select a local label width");
    if(v[i]==="modal_section_stack"&&isCall(i))
      flag(i,"settings screen must never create a nested section stack");
    if(scope==="show_sender_modal"&&v[i]==="transfer_form"&&isCall(i)){
      const root=v.indexOf("{",i+1);
      if(v.slice(i-2,i).join(" ")!=="settings_layout ::"||
         code.slice(i+2,root).join(" ")!==contractValues("body,!busy,|form|").join(" ")||
         pairs.get(root)>=pairs.get(i+1))
        flag(i,"sender transfer must enter its reviewed outer stack");
      else record.transferRoots.push(root);
    }
    if(v[i]==="interview_question"&&isCall(i)&&(scope!=="show_channel_modal"||v[i-2]!=="sections"||v[i-1]!=="."))
      flag(i,"interview question must use its approved private stack");
    if(!record)continue;
    if(["section","interview_question"].includes(v[i])&&isCall(i)){
      if(v[i-2]!=="sections"||v[i-1]!==".")flag(i,"section must use private stack");
      const marker=contractValues('FormLabel::required_if("연락처 정보",show_required.then_some(');
      const markedContact=scope==="sender_fields"&&code.slice(i+2,i+2+marker.length).join(" ")===marker.join(" ");
      let titleLiteral=markedContact?JSON.stringify("연락처 정보"):tokens[i+2]?.literal??"";
      if(v[i]==="interview_question"){
        const call=code.slice(i+2,pairs.get(i+1));
        const comma=call.findIndex((token,index)=>token===","&&parents[i+2+index]===i+1);
        const title=interviewQuestions.get(call.slice(0,comma).join(" "));
        titleLiteral=JSON.stringify(title??"");
        const inlineTitles=["거래 형태","parcel sender","order source kind","주문을 어디에서 받나요? (여러 개 선택 가능)","이 경로로 받은 주문은 어떻게 등록하나요? (여러 개 선택 가능)",
          "상품 가격","택배비","product VAT basis","product VAT charge","default dispatch location","free parcel policy","free parcel minimum","freight VAT charge","route name"];
        if(title&&!inlineTitles.includes(title)){
          const header=contractValues(`|ui|{crate::popup::interview_title(ui,${JSON.stringify(title)});`);
          if(call.slice(comma+1,comma+1+header.length).join(" ")!==header.join(" "))
            flag(i,"interview question must begin with its approved shared title");
        }
        const approvedContent={
          "route name":'|ui|{show_interview_route_name(ui,&mut modal.row);}',
          "parcel sender":'|ui|{show_interview_sender(ui,modal,&self.draft);}',
          "order source kind":'|ui|show_intake_kind(ui,modal)',
          "주문을 어디에서 받나요? (여러 개 선택 가능)":'|ui|{show_intake_sources(ui,modal,&kind);}',
          "이 경로로 받은 주문은 어떻게 등록하나요? (여러 개 선택 가능)":'|ui|{crate::popup::interview_multi_title(ui,"이 경로로 받은 주문은 어떻게 등록하나요?");show_registration_methods(ui,modal,editing);}',
        };
        if(approvedContent[title]&&call.slice(comma+1).join(" ")!==contractValues(approvedContent[title]).join(" "))
          flag(i,"interview question requires its approved title and input controls");
      }else if(scope==="show_channel_modal"&&[...interviewQuestions.values()].includes(JSON.parse(titleLiteral||'""')))
        flag(i,"interview question must use the shared interview panel");
      record.titles.push(titleLiteral);
      sectionBodies.push([i+1,pairs.get(i+1)]);
      const root=scope==="sender_fields"?fnBodies.get(scope):record.roots[0],parent=parents[i];
      if(["show_business_modal","show_sender_modal"].includes(scope)&&tokens[i+2]?.literal===JSON.stringify("상세 관리")){
        const prefix=contractValues("if let (Some(original),Some(permissions))=(original.as_ref(),permissions.as_ref()){");
        if(parents[parent]!==root||code.slice(parent-prefix.length+1,parent+1).join(" ")!==prefix.join(" "))
          flag(i,"detail group is allowed only for an existing record");
        const group=code.slice(i+2,pairs.get(i+1));
        const command='detail_action=permissions.draw(ui,blocked.then_some("편집 내용을 적용하거나 취소한 후 실행하세요."))';
        if(contractCount(group,command)!==1||
           group.filter(token=>token==="ui").length!==2)
          flag(i,"detail group must use the closed command owner");
      }else if(scope==="show_channel_modal"){

        // Each v4 section must sit inside its declared ordered tab and, where
        // applicable, the same dependency condition as the native form.
        const tabs=[0,1,2,3].map(tab=>"if modal.tab=="+tab+"{");
        const policy="if channel_current_policy(&modal.row){";
        const parcel="if (editing||channel_price_ready(modal))&&parcel_price{";
        const freightReady="if editing||modal.freight_vat.ready(){";
        const priced='if !modal.row["policy"]["pricing"].is_null()&&modal.row["policy"]["pricing"]!="MANUAL_QUOTE"{';
        const intakeEnabled="if intake_available{";
        const senderGate="if channel_offers_interview_sender(modal,&locations){";
        const conditions={
          "거래 형태":[tabs[0]],
          "parcel sender":[senderGate,tabs[0]],
          "order source kind":[intakeEnabled,tabs[0]],
          "주문을 어디에서 받나요? (여러 개 선택 가능)":["if !kind.is_empty(){",intakeEnabled,tabs[0]],
          "이 경로로 받은 주문은 어떻게 등록하나요? (여러 개 선택 가능)":["if modal.intake_committed{",intakeEnabled,tabs[0]],
          "상품 가격":[policy,tabs[2]],
          "product VAT basis":[priced,policy,tabs[2]],
          "product VAT charge":["if modal.product_vat.input_answered(){",priced,policy,tabs[2]],
          "입금 계좌":['if (editing||channel_payment_ready(modal,parcel_price))&&has_account_question{',tabs[2]],
          "상품이 출고되는 장소를 선택합니다. (여러 개 선택 가능)":[policy,tabs[1]],
          "default dispatch location":["if channel_offers_default_location(modal,editing){",policy,tabs[1]],
          "택배비":[parcel,policy,tabs[2]],
          "freight VAT charge":["if modal.freight_vat.input_answered(){",parcel,policy,tabs[2]],
          "free parcel policy":[freightReady,parcel,policy,tabs[2]],
          "free parcel minimum":["if channel_asks_free_parcel_minimum(modal){",freightReady,parcel,policy,tabs[2]],
          "고객에게 보낼 메시지에 어떤 이름을 넣을까요?":["if editing||channel_ready_through(modal,&locations)==3{",tabs[3]],
          "route name":['if editing||!field(&modal.row,"customerDisplayName").trim().is_empty(){',"if editing||channel_ready_through(modal,&locations)==3{",tabs[3]]
        };
        const chain=conditions[JSON.parse(titleLiteral||'""')];
        let current=parent,approved=Boolean(chain);
        for(const condition of chain??[]){
          const prefix=contractValues(condition);
          approved&&=code.slice(current-prefix.length+1,current+1).join(" ")===prefix.join(" ");
          current=parents[current];
        }
        if(!approved||current!==root)
          flag(i,"channel section requires its approved tab and dependency conditions");
        if(JSON.parse(titleLiteral||'""')==="parcel sender"){
          const sampledBeforeSender=contractValues("let intake_available=channel_can_answer_intake(modal,&locations,editing);"+senderGate);
          if(code.slice(parent-sampledBeforeSender.length+1,parent+1).join(" ")!==sampledBeforeSender.join(" "))
            flag(i,"the next question must sample sender readiness before drawing the second question");
        }
      }else if(scope==="show_sender_modal"){
        const prefix=contractValues("if let (Some(locations),Some(selected))=(locations.as_ref(),modal.location_selection.as_mut()){");
        if(parents[parent]!==root||code.slice(parent-prefix.length+1,parent+1).join(" ")!==prefix.join(" "))
          flag(i,"only the reviewed sender location condition may own an optional group");
      }else if(scope==="show_dispatch_modal"&&tokens[i+2]?.literal===JSON.stringify("상세 관리")){
        const prefix=contractValues("if let Some(original)=original{");
        if(parents[parent]!==root||code.slice(parent-prefix.length+1,parent+1).join(" ")!==prefix.join(" "))
          flag(i,"dispatch detail group is allowed only for an existing record");
        const group=code.slice(i+2,pairs.get(i+1));
        if(contractCount(group,"settings_layout::detail_actions(ui,active,Some(transfer_reason),toggle_reason,delete_reason)")!==1||
           group.filter(token=>token==="ui").length!==2)
          flag(i,"detail group must give its Ui only to the closed native command owner");
      }else if(parent!==root||!["{",";","}"].includes(v[i-3]))flag(i,"required section is not a direct callback statement");
    }
    if(v[i]==="sender_fields"&&isCall(i)){
      record.sender++;
      const parent=parents[i];
      const transfer=scope==="show_sender_modal"&&v[i+2]==="form"&&
        parents[parent]===record.transferRoots[0]&&
        code.slice(parent-3,parent+1).join(" ")===contractValues("if *new_mode{").join(" ");
      const editor=v[i+2]==="sections"&&parent===record.roots[0];
      if(v[i-2]!=="self"||v[i-1]!=="."||!(transfer||editor)||
        !["{",";","}"].includes(v[i-3]))
        flag(i,"sender fields must directly consume the owning editor or transfer stack");
    }
  }
  // Follow local calls and local function aliases from the restricted form,
  // not identically named variables or unrelated UI roles.
  const forbidden=new Set(["card","card_section","section_heading","heading","card_heading","section_divider","section_divider_symmetric",
    "section_divider_with_top_gap","soft_divider","modal_master_body_section","modal_form_stack","compact_group",
    "painter","label","add_space","spacing_mut","set_clip_rect","restrict_shared_clip","with_restricted_shared_clip","new_child","scope_builder",
    "with_layout","allocate_ui","allocate_ui_at_rect","fixed_form_region","body_region"]);
  const pending=[],visited=new Set();
  const inspect=i=>{
    const name=v[i];
    if(forbidden.has(name)&&v[i-1]!=="fn"&&(isCall(i)||[".","::"].includes(v[i-1])))
      flag(i,"editor-local geometry bypass: "+name);
    if(["modal_labeled_row","modal_labeled_row_with_width"].includes(name)&&isCall(i))
      flag(i,"grid-owned form may not choose a legacy row width");
    if(name==="Label"&&v[i+1]==="::"&&v[i+2]==="new")
      flag(i,"editor-local raw label constructor");
    if(fnTokens.has(name)&&v[i-1]!=="fn"&&
       (v[i-1]!=="::"||["self","Self"].includes(v[i-2]))&&
       (v[i-1]!=="."||["self","modal"].includes(v[i-2]))&&
       (isCall(i)||v[i-1]==="="||(v[i-1]==="("&&v[i+1]===")")))pending.push(name);
  };
  // The section body may return from its own closure, but the outer
  // composition must not return before the required groups are rendered.
  const inspectComposition=i=>{
    inspect(i);
    if(v[i]==="return"&&!sectionBodies.some(([a,b])=>a<i&&i<b))
      flag(i,"early return outside section body");
  };
  for(const [a,b] of roots)for(let i=a;i<b;i++)inspectComposition(i);
  for(const i of fnTokens.get("sender_fields")??[])if(v[i]==="return"&&!sectionBodies.some(([a,b])=>a<i&&i<b))
    flag(i,"early return outside sender section body");
  pending.push("sender_fields");
  while(pending.length){
    const name=pending.pop();if(visited.has(name))continue;visited.add(name);
    for(const i of fnTokens.get(name)??[])inspect(i);
  }
  for(const [name,rule] of expected){
    if(partial&&!scopes.includes(name))continue;
    const got=seen.get(name);
    if(got.roots.length!==(rule.role?1:0)||got.sender!==rule.sender||got.transferRoots.length!==(name==="show_sender_modal"?1:0)||
       JSON.stringify(got.titles)!==JSON.stringify(rule.titles.map(title=>JSON.stringify(title))))
      flag(0,"missing/reordered/duplicate group composition in "+name);
  }
  const channel=seen.get("show_channel_modal");
  if(channel.roots.length){
    const root=channel.roots[0],group=code.slice(root+1,pairs.get(root));
    if(contractCount(group,"let editing=original.is_some();\n    let tabs=[\"1  주문 접수\",\"2  출고지\",\"3  가격 및 결제\",\"4  이름 설정\"];\n    let tabs=std::array::from_fn::<_,4,_>(|index|{let selected=modal.tab==index;(tabs[index],selected,editing||selected||index<=modal.unlocked_tab.min(channel_ready_through(modal,&locations)))});\n    if let Some(tab)=sections.navigation_tabs(&tabs,None){modal.tab=tab;}")!==1)
      flag(0,"channel tabs must use the shared navigation strip and retain the draft");
  }
  const business=seen.get("show_business_modal");
  if(business.roots.length){
    const opt=v.findIndex((x,i)=>x==="collapsing_header"&&scopes[i]==="show_business_modal");
    const additional=v.findIndex((x,i)=>x==="section"&&scopes[i]==="show_business_modal"&&tokens[i+2]?.literal==='"추가 정보"');
    if(additional<0||opt<=additional||opt>=pairs.get(additional+1))
      flag(Math.max(opt,0),"optional information must be inside additional information");
  }
  return hits;
}
function settingsSectionSelfTest(){
  const valid="fn show_channel_modal(){popup::modal_editor_workspace(ui,title,close,true,|workspace|{\n  settings_layout::editor_sections(workspace,\"channel-editor-body\",height,true,true,&mut modal,|sections,modal|{\n    let editing=original.is_some();\n    let tabs=[\"1  주문 접수\",\"2  출고지\",\"3  가격 및 결제\",\"4  이름 설정\"];\n    let tabs=std::array::from_fn::<_,4,_>(|index|{let selected=modal.tab==index;(tabs[index],selected,editing||selected||index<=modal.unlocked_tab.min(channel_ready_through(modal,&locations)))});\n    if let Some(tab)=sections.navigation_tabs(&tabs,None){modal.tab=tab;}\n    if modal.tab==0{\n      sections.interview_question(!editing&&interview_order_type(&modal.row).is_empty(),|ui|{});\n      let intake_available=channel_can_answer_intake(modal,&locations,editing);\n      if channel_offers_interview_sender(modal,&locations){sections.interview_question(!editing&&modal.parcel_sender_draft.is_none(),|ui|{show_interview_sender(ui,modal,&self.draft);});}\n      if intake_available{\n        let kind=sections.interview_question(!editing&&modal.intake_kind.is_empty(),|ui|show_intake_kind(ui,modal));\n        if !kind.is_empty(){sections.interview_question(!editing&&!modal.intake_committed,|ui|{show_intake_sources(ui,modal,&kind);});}\n      if modal.intake_committed{\n        sections.interview_question(!editing&&!modal.registration_committed,|ui|{crate::popup::interview_multi_title(ui,\"이 경로로 받은 주문은 어떻게 등록하나요?\");show_registration_methods(ui,modal,editing);});\n      }\n      }\n    }\n    if modal.tab==2{\n      if channel_current_policy(&modal.row){sections.interview_question(!editing&&modal.row[\"policy\"][\"pricing\"].is_null(),|ui|{}); if !modal.row[\"policy\"][\"pricing\"].is_null()&&modal.row[\"policy\"][\"pricing\"]!=\"MANUAL_QUOTE\"{sections.interview_question(!editing&&!modal.product_vat.input_answered(),|ui|{});if modal.product_vat.input_answered(){sections.interview_question(!editing&&!modal.product_vat.ready(),|ui|{});}}if (editing||channel_price_ready(modal))&&parcel_price{sections.interview_question(!editing&&!modal.freight_vat.input_answered(),|ui|{}); if modal.freight_vat.input_answered(){sections.interview_question(!editing&&!modal.freight_vat.ready(),|ui|{});} if editing||modal.freight_vat.ready(){sections.interview_question(!editing&&!modal.free_parcel_answered,|ui|{});if channel_asks_free_parcel_minimum(modal){sections.interview_question(!editing&&!channel_free_parcel_ready(modal),|ui|{});}}}}\n      if (editing||channel_payment_ready(modal,parcel_price))&&has_account_question{sections.interview_question(!editing&&!modal.account_answered,|ui|{crate::popup::interview_title(ui,\"입금 계좌\");});}\n    }\n    if modal.tab==1{\n      if channel_current_policy(&modal.row){\n        sections.interview_question(!editing&&!modal.locations_committed,|ui|{crate::popup::interview_title(ui,\"상품이 출고되는 장소를 선택합니다. (여러 개 선택 가능)\");});\n        if channel_offers_default_location(modal,editing){sections.interview_question(!editing&&!modal.default_location_answered,|ui|{});}\n      }\n    }\n    if modal.tab==3{\n      if editing||channel_ready_through(modal,&locations)==3{\n        let awaiting_customer_name=!editing&&field(&modal.row,\"customerDisplayName\").trim().is_empty();\n        sections.interview_question(awaiting_customer_name,|ui|{crate::popup::interview_title(ui,\"고객에게 보낼 메시지에 어떤 이름을 넣을까요?\");});\n        if editing||!field(&modal.row,\"customerDisplayName\").trim().is_empty(){sections.interview_question(!editing&&field(&modal.row,\"name\").trim().is_empty(),|ui|{show_interview_route_name(ui,&mut modal.row);});}\n      }\n    }\n    (None,ink)\n  });\n});}";
  const audit=s=>auditSettingsSectionContracts(s,"settings_view.rs",true);
  assert.deepEqual(audit(valid),[]);
  assert.ok(audit(valid.replace("if modal.intake_committed{", "if true{")).length>0);
  assert.ok(audit(valid.replace("if channel_offers_interview_sender(modal,&locations){", "if true{")).length>0);
  assert.ok(audit(valid.replace("if intake_available{","if true{")).length>0);
  assert.ok(audit(valid.replace("let intake_available=channel_can_answer_intake(modal,&locations,editing);","let intake_available=true;")).length>0);
  assert.ok(audit(valid.replace("channel_ready_through(modal,&locations)","channel_ready_through(modal)")).length>0);
  assert.ok(audit(valid.replace('if editing||!field(&modal.row,"customerDisplayName").trim().is_empty(){', "if true{")).length>0);
  assert.ok(audit(valid.replace("editing||selected||index<=modal.unlocked_tab.min(channel_ready_through(modal,&locations))", "true")).length>0);
  assert.ok(audit(valid.replace("sections.interview_question(!editing&&modal.row[\"policy\"][\"pricing\"].is_null(),|ui|{});","")).length>0);
  assert.ok(audit(valid.replace("sections.interview_question","interview_question")).length>0);
  assert.ok(audit(valid.replace("sections.interview_question","card_section")).length>0);
  assert.ok(audit(valid.replace("|ui|{}","|ui|{ui.add_space(4.0);}")).length>0);
  assert.ok(audit(valid.replace("|ui|{}","|ui|{popup::modal_labeled_row_with_width(ui,label,width,draw);}")).length>0);
  assert.ok(audit(valid.replace("settings_layout::editor_sections","fake::editor_sections")).length>0);
  assert.ok(audit(valid.replace("sections.interview_question(!editing&&modal.row[\"policy\"][\"pricing\"].is_null(),|ui|{});", "if false{sections.interview_question(!editing&&modal.row[\"policy\"][\"pricing\"].is_null(),|ui|{});}")).length>0);
  assert.ok(audit(valid.replace("|ui|{}","|ui|{extra_gap(ui);}")+"fn extra_gap(ui:&mut Ui){ui.add_space(gap);}").length>0);
  assert.ok(audit(valid.replace("|ui|{}","|ui|{let f=extra_title;f(ui);}")+"fn extra_title(ui:&mut Ui){ui.label(title);}").length>0);
  assert.ok(audit(valid.replace("|ui|{}","|ui|{card(ui,title,draw);}")).length>0);
  assert.ok(audit(valid.replace("(None,ink)","body.label(title);(None,ink)")).length>0);
  assert.ok(audit('fn unrelated(){card_section(ui,title,body);}').length>0);
  assert.ok(audit('fn show_sender_modal(){self.sender_fields(ui,row);}').length>0);
  assert.ok(audit('fn show_sender_modal(){crate::popup::modal_section_stack(ui,None,|sections|self.sender_fields(sections,&mut modal.row));}').some(hit=>hit.rule.includes("nested section stack")));
  assert.ok(auditSettingsSectionContracts("impl Deref for ModalSectionStack<'_>{}","other.rs").length>0);
  for(const call of ["self::extra_gap(ui);","(extra_gap)(ui);"]){
    assert.ok(audit(valid.replace("|ui|{}","|ui|{"+call+"}")+
      "fn extra_gap(ui:&mut Ui){ui.add_space(gap);}").length>0);
  }
  assert.ok(audit(valid.replace("|ui|{}","|ui|{ui.add(egui::Label::new(title));}")).length>0);
  assert.ok(audit(valid.replace("sections.interview_question(!editing&&modal.row[\"policy\"][\"pricing\"].is_null(),|ui|{}", "if busy{return (None,ink);}sections.interview_question(!editing&&modal.row[\"policy\"][\"pricing\"].is_null(),|ui|{}")).length>0);
  assert.ok(audit(valid.replace("height,true,true","height,true,false")).length>0);
  assert.ok(audit(valid.replace("editing||selected||index<=modal.unlocked_tab.min(channel_ready_through(modal,&locations))","editing")).length>0);
  assert.ok(audit(valid.replace("sections.interview_question(!editing&&!modal.registration_committed","sections.interview_question(!editing&&!modal.intake_committed")).length>0);
  assert.ok(audit(valid.replace("if (editing||channel_price_ready(modal))&&parcel_price{","if true{")).length>0);
  assert.ok(audit(valid.replace("(None,ink)",'sections.section("상세 관리",|ui|{});(None,ink)')).length>0);
  const dispatch='fn show_dispatch_modal(){popup::modal_editor_workspace(ui,title,close,true,|workspace|{settings_layout::editor_sections(workspace,"dispatch-editor-body",height,!busy,true,&mut modal,|sections,modal|{sections.section("입출고지 정보",|ui|{});if let Some(original)=original{sections.section("상세 관리",|ui|{detail_action=settings_layout::detail_actions(ui,active,Some(transfer_reason),toggle_reason,delete_reason);});}(None,ink)});});}';
  assert.equal(audit(dispatch).length,0);
  assert.ok(audit(dispatch.replace("detail_action=settings_layout","button::action(ui,caption,role,true);detail_action=settings_layout")).length>0);
  assert.ok(audit(dispatch.replace("detail_action=settings_layout","let alias=ui;extra(alias);detail_action=settings_layout")).length>0);
  assert.ok(audit(dispatch.replace("detail_actions(ui,active","detail_actions(other,active")).length>0);
  const owner=`pub(crate) struct ModalSectionStack<'a>{form:ModalFormStack<'a>,flow:ModalSectionFlow,content_width:f32,animate_new_question:bool,}
    impl ModalSectionStack<'_>{pub(crate) fn set_interview_reveal(&mut self,enabled:bool){self.animate_new_question=enabled;}
    pub(crate) fn interview_question<R>(&mut self,current:bool,contents:impl FnOnce(&mut Ui)->R)->R{
        if self.flow.advance(){self.form.ui.add_space(theme::SPACE_12);}let width=self.content_width;
        self.form.compact_group(|group|{Frame::NONE.corner_radius(MODAL_SECTION_RADIUS).fill(fill).show(group,|body|{
          body.apply_shared_width(crate::ui_layout::geometry::CardWidthPolicy::Fixed,(width-20.0).max(1.0));contents(body)
        }).inner})}
    pub(crate) fn interview_next(&mut self,enabled:bool,show_leading:bool,leading:impl FnOnce(&mut Ui))->bool{let opacity=crate::ui_effects::interview_action_opacity(self.form.ui,"interview-next-reveal",enabled&&self.form.ui.is_enabled());if (!enabled&&!show_leading)||!self.form.ui.is_enabled(){return false;}self.form.ui.add_space(theme::SPACE_8);self.form.ui.shared_allocate_ui_with_layout(egui::vec2(self.content_width,theme::ACTION_STANDARD_HEIGHT),Layout::left_to_right(Align::Center),|ui|{ui.columns(2,|columns|{if show_leading{columns[0].with_layout(Layout::left_to_right(Align::Center),leading);}enabled&&columns[1].with_layout(Layout::right_to_left(Align::Center),|right|{crate::ui_effects::reveal_paint(right,|right|(crate::button::action(right,"다음",theme::ButtonRole::Progression,true).clicked(),opacity))}).inner})}).inner}
    pub(crate) fn navigation_tabs(&mut self,labels:&[(&str,bool,bool)],reveal:Option<f32>)->Option<usize>{let tabs=self.form.ui.scope(|ui|crate::button::management_tabs(ui,labels,reveal));#[cfg(test)] crate::ui_test_support::record_component_geometry("modal navigation tabs",tabs.response.rect,self.form.ui.clip_rect(),None);self.form.ui.add_space(MODAL_NAVIGATION_TAB_BODY_GAP);tabs.inner}
    pub(crate) fn section<R>(&mut self,title:&str,contents:impl FnOnce(&mut Ui)->R)->R{
      let content_width=self.content_width;
      if self.flow.advance(){let _rule=self.form.ui.scope(|divider|{
        divider.apply_shared_width(crate::ui_layout::geometry::CardWidthPolicy::Fixed,content_width);
        ModalSectionFlow::rule(divider)}).inner;}
      self.form.compact_group(|group|{
        group.apply_shared_width(crate::ui_layout::geometry::CardWidthPolicy::Fixed,content_width);
        crate::ui_primitives::section_title(group,title);contents(group)})}}
    const MODAL_LABEL_GRID_TAG:&str="asterism.modal.label_grid";
    fn modal_label_grid(ui:&Ui)->Option<ModalGrid>{
      ui.stack().iter().find_map(|node|node.tags().get_downcast::<ModalGrid>(MODAL_LABEL_GRID_TAG).cloned())
    }
    pub(crate) fn modal_section_stack<R>(ui:&mut Ui,contents:impl FnOnce(&mut ModalSectionStack<'_>)->R)->R{
      let grid=modal_label_grid(ui).expect("modal section stack requires a measured form");
      ui.scope(|form|{modal_master_controlled_spacing(form);
        let bounds=form.available_rect_before_wrap();let right=grid.right;let content_width=(bounds.right().min(right)-bounds.left()).max(1.0);
        let result=contents(&mut ModalSectionStack{form:ModalFormStack{ui:form},flow:ModalSectionFlow::default(),content_width,animate_new_question:false});result}).inner}
    pub(crate) fn modal_form_row_spacing(ui:&mut Ui){}
    const FIXED_FORM_FRAME_RIGHT:f32=theme::SPACE_4-theme::FRAME_STROKE_WIDTH;
    fn fixed_form_editor_window(){
      let right_chrome_reserve=theme::MODAL_PANEL_PADDING_X-FIXED_FORM_FRAME_RIGHT;
      let content_width=width+right_chrome_reserve;
      frame.inner_margin.right=FIXED_FORM_FRAME_RIGHT as i8;
    }
    fn body_region(){
      let right=if self.right_chrome_reserve>0.0{0.0}else{theme::MODAL_MASTER_CONTENT_INSET};
      modal_plain_body_region(self.ui,right,contents);
    }
    fn measured_labeled_row(){
      line.spacing_mut().item_spacing.x=grid.as_ref().map_or(theme::SPACE_12,|grid|grid.gap);
      line.spacing_mut().interact_size.y=theme::INPUT_HEIGHT;
      let label_rect=form_field_label_sized(line,label,width).rect;
      line.spacing_mut().item_spacing.x=theme::SPACE_8;
      let result=control(line);(result,label_rect,line.clip_rect())
    } `;
  const ownerAudit=s=>auditSettingsSectionContracts(s,"popup/mod.rs",true);
  assert.deepEqual(ownerAudit(owner),[]);
  assert.ok(ownerAudit(owner.replace("if self.flow.advance(){self.form.ui.add_space(theme::SPACE_12);}","let _=self.flow.advance();")).length>0);
  assert.ok(ownerAudit(owner.replace("if (!enabled&&!show_leading)||!self.form.ui.is_enabled(){return false;}","")).length>0);
  assert.ok(ownerAudit(owner.replace("self.form.ui.add_space(MODAL_NAVIGATION_TAB_BODY_GAP);","")).length>0);
  assert.ok(ownerAudit(owner.replace("self.form.ui.add_space(MODAL_NAVIGATION_TAB_BODY_GAP);","self.form.ui.add_space(theme::SPACE_8);")).length>0);
  assert.ok(ownerAudit(owner.replace("tabs.inner","None")).length>0);
  assert.ok(ownerAudit(owner.replace("frame.inner_margin.right=FIXED_FORM_FRAME_RIGHT as i8;","")).length>0);
  assert.ok(ownerAudit(owner.replace("grid.as_ref().map_or(theme::SPACE_12,|grid|grid.gap)","theme::SPACE_8")).length>0);
  assert.ok(ownerAudit(owner.replace("let content_width=(bounds.right().min(right)-bounds.left()).max(1.0);","let content_width=999.0;")).length>0);
  assert.ok(ownerAudit(owner.replace("let content_width=(bounds.right().min(right)-bounds.left()).max(1.0);","let content_width=bounds.width();")).length>0);
  assert.ok(ownerAudit(owner.replace("Fixed,content_width);","Fixed,divider.available_width());")).length>0);
  assert.ok(ownerAudit(owner.replace("group.apply_shared_width(crate::ui_layout::geometry::CardWidthPolicy::Fixed,content_width);","")).length>0);
  assert.ok(ownerAudit(owner.replace("contents(group)","group.restrict_shared_clip(rect);contents(group)")).length>0);
}

// MAX-FORM: an approved finite-form height must flow unchanged into both
// the native window and its viewport. Checking a helper name somewhere in
// a file is insufficient: shadowing, clamping, wrong-role calls and dead
// decoys must all fail at the owning function.
function auditMaximumFormHeight(source,file){
  const tokens=productionTokens(source),v=tokens.map(t=>t.v),code=tokens.map(t=>t.literal??t.v);
  const pairs=delimiterPairs(v),scopes=functionScopes(v,pairs);
  const hits=[],flag=rule=>hits.push({line:1,rule:"maximum form height contract: "+rule});
  const scope=name=>code.filter((_,i)=>scopes[i]===name);
  const expect=(values,pattern,count=1)=>{
    if(contractCount(values,pattern)!==count)flag("requires "+pattern+" ("+count+")");
  };
  const exact=(name,body)=>{
    if(scope(name).join(" ")!==contractValues(body).join(" "))flag(name+" must retain the approved calculation");
  };
  // Finite-form compact choices require an admitted measurement/render pair.
  // The generic composition registry alone cannot establish height ownership.
  for(const name of ["compact_choice_layout","compact_choice_group"]){
    const approved=file==="checkbox/mod.rs"||file==="settings_layout.rs"?1:0;
    expect(code,name,approved);
  }
  const roles=["dispatch","business","channel","sender"];
  const ownerNames=new Set(["maximum_fixed_form_body_height","transfer_body_height",...roles.map(r=>r+"_editor_body_height")]);
  if(!["settings_view.rs","settings_layout.rs","popup/mod.rs","theme.rs","checkbox/mod.rs","freight_manager.rs","ui_layout/geometry.rs"].includes(file)){
    if(v.some(x=>ownerNames.has(x)||["paint_form_grid_divider","paint_modal_grid_dividers","MODAL_FORM_GRID_GAP","COMPACT_CHOICE_COLUMN_MIN_WIDTH","COMPACT_CHOICE_COLUMN_GAP","COMPACT_CHOICE_ROW_HEIGHT","COMPACT_CHOICE_ROW_GAP"].includes(x)))flag("unreviewed maximum-height or form-grid API consumer");
    return hits;
  }
  if(file==="settings_view.rs"){
    for(const role of roles){
      const body=scope("show_"+role+"_modal");
      expect(body,"let width=crate::popup::modal_bounded_content_width(area.width(),"+(role==="channel"?"724.0":"560.0")+");");
      expect(body,"let height=settings_layout::"+role+"_editor_body_height(ctx,area,width"+(role==="channel"?"":",original.is_some()")+");");
      const enabled=role==="channel"?"!modal.confirm_discard":"!busy";
      expect(body,'crate::popup::fixed_form_editor_window(ctx,title,"'+role+'-editor",area,width,height,'+enabled+',|workspace|{');
      expect(body,'settings_layout::editor_sections(workspace,"'+role+'-editor-body",height,');
      expect(body,"height",3);
      expect(body,"fixed_form_editor_window",1);
      expect(body,"editor_sections",1);
    }
    for(const role of roles)expect(code,role+"_editor_body_height",1);
    expect(scope("show_sender_modal"),"settings_layout::transfer_mode_tabs(ui,role,*new_mode)");
    expect(scope("show_account_transfer"),"settings_layout::transfer_mode_tabs(content,role,transfer.new_mode)");
    expect(code,"maximum_fixed_form_body_height",0);
    expect(code,"modal_editor_body_max_height",0);
  }
  if(file==="freight_manager.rs"){
    const body=scope("show_amount_tariff_editor");
    expect(code,"maximum_fixed_form_body_height",1);
    expect(body,"let width=crate::popup::modal_bounded_content_width(area.width(),420.0);");
    expect(body,"let height=crate::popup::maximum_fixed_form_body_height(area,width,theme::SPACE_24,|_|[(3,3.0*theme::INPUT_HEIGHT),if editing{(2,2.0*theme::INPUT_HEIGHT)}else{(0,0.0)}]);");
    expect(body,'crate::popup::fixed_form_editor_window(ctx,"금액별 운임 설정","amount-tariff-editor",area,width,height,!writing,|workspace|{');
    expect(body,'crate::settings_view::settings_layout::editor_sections(workspace,"amount-tariff-body",height,enabled,true,editor,');
    expect(body,"modal_grid_row",3);
    expect(body,"height",3);
    for(const name of ownerNames)if(name!=="maximum_fixed_form_body_height")expect(code,name,0);
  }
  if(file==="settings_layout.rs"){
    for(const role of roles)expect(code,role+"_editor_body_height",1);
    expect(code,"maximum_fixed_form_body_height",5);
    expect(code,"modal_editor_body_max_height",0);
    expect(code,"transfer_body_height",2);
    const transfer=scope("transfer_dialog");
    expect(transfer,"let width=crate::popup::modal_bounded_content_width(area.width(),560.0);");
    expect(transfer,"let height=transfer_body_height(ctx,area,width,role);");
    expect(transfer,"crate::popup::fixed_form_editor_window(ctx,title,window,area,width,height,!busy,|workspace|{");
    expect(transfer,"workspace.fixed_form_region(body,height,|form|");
    expect(transfer,"crate::popup::measured_form_grid(form,transfer_label_width(ctx,role),minimum,render)");
    expect(transfer,"height",3);
    expect(scope("editor_sections"),"workspace.fixed_form_region(id,height,|body|{");
    expect(scope("editor_sections"),"height",1);
    expect(code,"const FORM_STATUS_LINE_HEIGHT:f32=theme::SPACE_24;");
    expect(code,"const TRANSFER_CHOICE_MIN_PANE_WIDTH:f32=214.0;");
    expect(scope("transfer_choices"),"modal_body_pair_with_gap(group,selected,TRANSFER_CHOICE_MIN_PANE_WIDTH,theme::SPACE_24,");
    expect(scope("transfer_error"),"fixed_status_slot(body,width,FORM_STATUS_LINE_HEIGHT,message,message,");
    exact("editor_control_widths","{ let address = InputAction :: AddressSearch . button_width_at ( ctx , style ) ; let lookup = InputAction :: BusinessLookup . button_width_at ( ctx , style ) ; let minimum = detail_action_min_at ( ctx , style ) . max ( address ) . max ( lookup ) ; ( minimum , address , lookup ) }");
    exact("input_action_is_stacked","{ value_width < ADDRESS_INPUT_MIN_WIDTH + theme :: SPACE_8 + button_width }");
    exact("button_width_at","{ crate :: button :: registry_action_width_at ( ctx , style , self . caption ( ) , theme :: ButtonRole :: Standard , theme :: SETTINGS_DISPATCH_ADDRESS_SEARCH_WIDTH ) }");
    exact("detail_action_min_at","{ [ ( \"연결 정보 이전\" , theme :: ButtonRole :: Standard ) , ( \"일시 중지\" , theme :: ButtonRole :: Standard ) , ( \"사용 재개\" , theme :: ButtonRole :: Standard ) , ( \"삭제\" , theme :: ButtonRole :: Danger ) , ] . into_iter ( ) . map ( | ( caption , role ) | crate :: button :: registry_action_width_at ( ctx , style , caption , role , 0.0 ) ) . fold ( 0.0 , f32 :: max ) }");
    exact("field_rows","{(count,count as f32*theme::INPUT_HEIGHT)}");
    exact("detail_rows","{field_rows(if editing{count}else{0})}");
    exact("input_action_extra_height","{ if input_action_is_stacked ( value_width , button_width ) { theme :: ACTION_STANDARD_HEIGHT . max ( theme :: INPUT_HEIGHT ) + theme :: SPACING } else { 0.0 } }");
    exact("dispatch_editor_body_height","{ crate :: popup :: maximum_fixed_form_body_height ( area , width , FORM_STATUS_LINE_HEIGHT , | body_width | { let ( value_width , address_width , _ ) = measured_editor_value_widths ( ctx , body_width , \"dispatch-editor-body\" ) ; let checkbox_height = fulfillment_choice_height ( ctx , value_width ) ; let address_height = theme :: INPUT_HEIGHT + input_action_extra_height ( value_width , address_width ) ; [ ( 6 , 4.0 * theme :: INPUT_HEIGHT + address_height + checkbox_height ) , if editing { ( 3 , 3.0 * theme :: INPUT_HEIGHT ) } else { ( 0 , 0.0 ) } , ] } ) }");
    exact("fulfillment_choice_height","{let labels=fulfillment_display_labels();crate::checkbox::compact_choice_layout(ctx,&ctx.style(),value_width,&labels).2.max(theme::INPUT_HEIGHT)}");
    exact("fulfillment_choices","{\n    let labels=fulfillment_display_labels();\n    let mut display_selected=FULFILLMENT_DISPLAY_ORDER.map(|index|selected[index]);\n    crate::popup::modal_grid_row(ui,label,|line|{\n        crate::checkbox::compact_choice_group(line,\"dispatch-fulfillment\",&mut display_selected,&labels,true);\n    });\n    for (index,checked) in FULFILLMENT_DISPLAY_ORDER.into_iter().zip(display_selected){\n        selected[index]=checked;\n    }\n}");
    exact("business_editor_body_height","{ crate :: popup :: maximum_fixed_form_body_height ( area , width , FORM_STATUS_LINE_HEIGHT , | body_width | { let ( value_width , address_width , lookup_width ) = measured_editor_value_widths ( ctx , body_width , \"business-editor-body\" ) ; let lookup_extra = input_action_extra_height ( value_width , lookup_width ) ; let address_extra = input_action_extra_height ( value_width , address_width ) ; [ ( 9 , 9.0 * theme :: INPUT_HEIGHT + lookup_extra ) , ( 7 , 7.0 * theme :: INPUT_HEIGHT + address_extra ) , field_rows ( 2 ) , detail_rows ( editing , 2 ) , ] } ) }");
    exact("channel_editor_body_height","{\n    let budget=|tab:usize|crate::popup::maximum_fixed_form_body_height(area,width,\n        FORM_STATUS_LINE_HEIGHT+crate::button::management_tabs_height()+crate::popup::MODAL_NAVIGATION_TAB_BODY_GAP,|body_width|{\n        let (value_width,_,_)=measured_editor_value_widths(ctx,body_width,\"channel-editor-body\");\n        let manage_width=InputAction::Manage.button_width_at(ctx,&ctx.style());\n        let managed=(2,2.0*(theme::INPUT_HEIGHT+input_action_extra_height(value_width,manage_width)));\n        let narrow=body_width<450.0;\n        match tab{\n            0=>[field_rows(if narrow{15}else{11}),field_rows(4),(0,0.0),(0,0.0)],\n            1=>[(1,CHANNEL_LOCATION_LIST_HEIGHT),managed,field_rows(2),(0,0.0)],\n            2=>[field_rows(2),(7,7.0*theme::INPUT_HEIGHT+2.0*theme::SPACE_8+4.0*theme::SPACE_12),(0,0.0),(0,0.0)],\n            3=>[field_rows(3),(0,0.0),(0,0.0),(0,0.0)],\n            _=>unreachable!(),\n        }\n    });\n    budget(0).max(budget(1)).max(budget(2)).max(budget(3))\n}");
    exact("sender_field_sections","{ let ( minimum , address_width , _ ) = editor_control_widths ( ctx , & ctx . style ( ) ) ; let ( _ , value_width ) = crate :: popup :: measured_form_grid_geometry ( body_width , minimum , preferred ) ; [ field_rows ( 2 ) , ( 3 , 3.0 * theme :: INPUT_HEIGHT + input_action_extra_height ( value_width , address_width ) ) , field_rows ( 2 ) ] }");
    exact("sender_editor_body_height","{ crate :: popup :: maximum_fixed_form_body_height ( area , width , FORM_STATUS_LINE_HEIGHT , | body_width | { let [ identity , address , contact ] = sender_field_sections ( ctx , body_width , editor_label_width ( ctx , \"sender-editor-body\" ) ) ; [ identity , address , contact , detail_rows ( editing , 3 ) ] } ) }");
    exact("mode_labels","{ match self { Self::Account=>Some([\"등록된 계좌 선택\",\"신규 계좌 등록\"]), Self::Sender=>Some([\"등록된 송하인 선택\",\"신규 송하인 등록\"]), Self::Dispatch=>None, } }");
    exact("transfer_mode_tabs_height","{ role.mode_labels().map_or(0.0,|labels|crate::button::management_pair_tabs_height_at(ctx,&ctx.style(),width,labels)) }");
    exact("transfer_mode_tabs","{ let [existing,new]=role.mode_labels().expect(\"transfer role has registration modes\"); crate::button::management_subtabs(ui,&[(existing,!new_mode,true),(new,new_mode,true)]) }");
    exact("dialog","{ match self{ Self::Account=>(\"계좌 이전\",\"account-transfer-backdrop\",\"account-transfer\",\"account-transfer-body\",\"이전 적용\"), Self::Dispatch=>(\"입출고지 이전\",\"dispatch-transfer-backdrop\",\"dispatch-transfer\",\"dispatch-transfer-body\",\"이전 적용\"), Self::Sender=>(\"송하인 이전\",\"sender-transfer-backdrop\",\"sender-transfer\",\"sender-transfer-body\",\"이전 적용\"), } }");
    exact("transfer_body_height","{ let error_height = if matches ! ( role , TransferRole :: Sender ) { theme :: MANAGEMENT_COMPACT_ROW_HEIGHT } else { FORM_STATUS_LINE_HEIGHT } ; crate :: popup :: maximum_fixed_form_body_height ( area , width , error_height , | body_width | { let field = theme :: INPUT_HEIGHT ; let gap = theme :: SPACING ; let status = theme :: MANAGEMENT_COMPACT_ROW_HEIGHT ; let tabs = transfer_mode_tabs_height ( ctx , body_width , role ) ; let choice_rows = if matches ! ( role , TransferRole :: Dispatch ) { 5 } else if crate :: ui_layout :: geometry :: pair_fits ( body_width - 2.0 * theme :: SPACE_12 , TRANSFER_CHOICE_MIN_PANE_WIDTH , theme :: SPACE_24 ) { 2 } else { 3 } ; let choice_height = field + choice_rows as f32 * field + 2.0 * theme :: SPACE_12 + status ; let ( target , [ identity , address , contact ] ) = match role { TransferRole :: Dispatch => ( field_rows ( 1 ) , [ ( 0 , 0.0 ) ; 3 ] ) , TransferRole :: Account => ( ( 6 , tabs + 4.0 * field + status ) , [ ( 0 , 0.0 ) ; 3 ] ) , TransferRole :: Sender => ( ( 1 , tabs ) , sender_field_sections ( ctx , body_width , transfer_label_width ( ctx , role ) ) ) , } ; [ ( 1 , 2.0 * field + gap ) , ( 3 , choice_height ) , target , identity , address , contact ] } ) }");
  }
  if(file==="ui_layout/geometry.rs"){
    exact("pair_fits","{ width >= 2.0 * minimum_pane_width + gap }");
  }
  if(file==="checkbox/mod.rs"){
    // Protect native checkbox semantics as well as the compact form budget.
    exact("management_table_checkbox_rect","{debug_assert!(icon_width>=0.0&&icon_spacing>=0.0);egui::Rect::from_center_size(egui::pos2(cell.center().x,vertical_area.center().y),egui::vec2(icon_width+icon_spacing,vertical_area.height().min(theme::INPUT_HEIGHT)))}");
    exact("management_table_checkbox","{let rect=management_table_checkbox_rect(cell,vertical_area,ui.spacing().icon_width,ui.spacing().icon_spacing);let rect=crate::ui_layout::geometry::aligned_rect(rect);let clip=cell.intersect(vertical_area).intersect(ui.clip_rect());let mut builder=egui::UiBuilder::new().id_salt(id).aligned_max_rect(rect).layout(egui::Layout::left_to_right(egui::Align::Center));if !enabled{builder=builder.disabled();}ui.scope_builder(builder,|control|{control.restrict_shared_clip(clip);checkbox(control,checked,\"\",true)}).inner}");
    exact("checkbox","{let original_style=ui.style().clone();if *checked&&enabled&&ui.is_enabled(){crate::highlight::checked_checkbox(ui);}let response=ui.add_enabled(enabled,egui::Checkbox::new(checked,crate::typography::form_control_label(label)));ui.set_style(original_style);if response.changed(){ui.ctx().request_repaint();}#[cfg(test)]crate::ui_test_support::record_control_response(\"checkbox\",&response,ui.clip_rect(),None);crate::floating_notice::remember_response(ui.ctx(),&response);response}");
    exact("compact_group","{ui.with_layout(Layout::top_down(Align::Min),|group|{group.spacing_mut().interact_size.y=COMPACT_CHOICE_ROW_HEIGHT;group.spacing_mut().item_spacing.y=COMPACT_CHOICE_ROW_GAP;render(group)}).inner}");
    exact("checkbox_list_row","{\n    let row_id=ui.make_persistent_id((\"checkbox-list-row\",id));\n    ui.shared_allocate_ui_with_layout(\n        Vec2::new(ui.available_width(),height),\n        Layout::left_to_right(Align::Center),\n        |row|{\n            row.scope_builder(egui::UiBuilder::new().id(row_id),|cell|{\n                checkbox(cell,checked,label,enabled)\n            }).inner\n        }\n    ).inner\n}");
    expect(code,"const COMPACT_CHOICE_ROW_HEIGHT:f32=theme::SPACE_24;");
    expect(code,"const COMPACT_CHOICE_ROW_GAP:f32=theme::SPACE_4;");
    expect(code,"const COMPACT_CHOICE_COLUMN_MIN_WIDTH:f32=112.0;");
    expect(code,"const COMPACT_CHOICE_COLUMN_GAP:f32=theme::SPACE_8;");
    exact("compact_choice_column_metrics","{\n    let spacing=&style.spacing;\n    let mut column=COMPACT_CHOICE_COLUMN_MIN_WIDTH;\n    let mut single_line=spacing.icon_width<=COMPACT_CHOICE_ROW_HEIGHT;\n    for label in labels{\n        let galley=egui::WidgetText::from(crate::typography::form_control_label(label)).into_galley_impl(ctx,style,\n            egui::text::TextWrapping::no_max_width(),egui::FontSelection::default(),Align::Min);\n        column=column.max((galley.size().x+spacing.icon_width+spacing.icon_spacing\n            +2.0*spacing.button_padding.x).max(spacing.interact_size.x).ceil());\n        single_line&=galley.rows.len()<=1&&galley.size().y<=COMPACT_CHOICE_ROW_HEIGHT;\n    }\n    (column,single_line)\n}");
    exact("compact_choice_wrapped_row_height","{\n    let spacing=&style.spacing;\n    let text_width=(width-spacing.icon_width-spacing.icon_spacing).max(0.0);\n    let galley=egui::WidgetText::from(crate::typography::form_control_label(label)).into_galley_impl(ctx,style,\n        egui::text::TextWrapping::from_wrap_mode_and_width(egui::TextWrapMode::Wrap,text_width),\n        egui::FontSelection::default(),Align::Min);\n    galley.size().y.max(COMPACT_CHOICE_ROW_HEIGHT).max(spacing.icon_width)\n}");
    exact("compact_choice_placement","{\n    let (column,single_line)=compact_choice_column_metrics(ctx,style,labels);\n    let columns=if single_line&&labels.len()>1&&crate::ui_layout::geometry::pair_fits(\n        available,column,COMPACT_CHOICE_COLUMN_GAP){2}else{1};\n    let width=if columns==2{2.0*column+COMPACT_CHOICE_COLUMN_GAP}else{column.min(available.max(0.0))};\n    let needs_wrapped_height=columns==1&&(!single_line||width<column);\n    (columns,width,needs_wrapped_height)\n}");
    exact("compact_choice_layout","{\n    if labels.is_empty(){return (1,0.0,0.0);}\n    let (columns,width,needs_wrapped_height)=compact_choice_placement(ctx,style,available,labels);\n    let rows=labels.len().div_ceil(columns);\n    let base=rows as f32*COMPACT_CHOICE_ROW_HEIGHT+rows.saturating_sub(1) as f32*COMPACT_CHOICE_ROW_GAP;\n    let height=if needs_wrapped_height{\n        base+labels.iter().map(|label|compact_choice_wrapped_row_height(ctx,style,width,label)\n            -COMPACT_CHOICE_ROW_HEIGHT).sum::<f32>()\n    }else{base};\n    (columns,width,height)\n}");
    exact("compact_choice_group","{\n    assert_eq!(selected.len(),labels.len());\n    if labels.is_empty(){return;}\n    let group_id=ui.make_persistent_id((\"compact-choice-group\",id));\n    let (columns,width,_)=compact_choice_placement(ui.ctx(),ui.style(),ui.available_width(),labels);\n    compact_group(ui,|group|{\n        group.apply_shared_width(CardWidthPolicy::Fixed,width);\n        group.spacing_mut().item_spacing.x=COMPACT_CHOICE_COLUMN_GAP;\n        group.style_mut().wrap_mode=Some(egui::TextWrapMode::Wrap);\n        let draw=|pane:&mut Ui,selected:&mut [bool],start:usize,step:usize|{\n            for index in (start..labels.len()).step_by(step){\n                // Global child identity excludes the responsive column parent\n                // and its transient auto-ID salt. Native checkbox owns focus.\n                pane.scope_builder(egui::UiBuilder::new().id(group_id.with(index)),\n                    |cell|checkbox(cell,&mut selected[index],labels[index],enabled));\n            }\n        };\n        if columns==2{\n            group.columns(2,|cols|{\n                draw(&mut cols[0],selected,0,2);\n                draw(&mut cols[1],selected,1,2);\n            });\n        }else{\n            draw(group,selected,0,1);\n        }\n    });\n}");
  }
  if(file==="theme.rs"){
    expect(code,"pub const MODAL_FORM_GRID_GAP:f32=SPACE_24;");
    exact("paint_form_grid_divider","{painter.rect_filled(rect,0.0,SUBTLE_BOUNDARY);}");
  }
  if(file==="popup/mod.rs"){
    exact("section","{ modal_master_body_section ( self . ui , title , contents ) } { let content_width = self . content_width ; if self . flow . advance ( ) { let _rule = self . form . ui . scope ( | divider | { divider . apply_shared_width ( crate :: ui_layout :: geometry :: CardWidthPolicy :: Fixed , content_width ) ; ModalSectionFlow :: rule ( divider ) } ) . inner ; # [ cfg ( test ) ] crate :: ui_test_support :: record_component_geometry ( \"editor section boundary\" , _rule , self . form . ui . clip_rect ( ) , None ) ; } self . form . compact_group ( | group | { group . apply_shared_width ( crate :: ui_layout :: geometry :: CardWidthPolicy :: Fixed , content_width ) ; crate :: ui_primitives :: section_title ( group , title ) ; let grid = modal_label_grid ( group ) . expect ( \"section requires grid\" ) ; let previous = std :: mem :: take ( & mut * grid . runs . lock ( ) . expect ( \"form runs\" ) ) ; let result = contents ( group ) ; let runs = std :: mem :: replace ( & mut * grid . runs . lock ( ) . expect ( \"form runs\" ) , previous ) ; paint_modal_grid_dividers ( group , & runs , theme :: MODAL_FORM_GRID_GAP ) ; # [ cfg ( test ) ] crate :: ui_test_support :: record_component_geometry ( \"editor section group\" , group . min_rect ( ) , group . clip_rect ( ) , None ) ; result } ) }");
    exact("modal_label_grid","{ ui . stack ( ) . iter ( ) . find_map ( | node | node . tags ( ) . get_downcast :: < ModalGrid > ( MODAL_LABEL_GRID_TAG ) . cloned ( ) ) }");
    exact("modal_body_pair_with_gap","{ if crate :: ui_layout :: geometry :: pair_fits ( ui . available_width ( ) , minimum_pane_width , gap ) { ui . scope ( | pair | { pair . spacing_mut ( ) . item_spacing . x = gap ; pair . columns ( 2 , | cols | { left ( & mut cols [ 0 ] , state ) ; right ( & mut cols [ 1 ] , state ) ; } ) ; } ) ; } else { left ( ui , state ) ; right ( ui , state ) ; } }");
    expect(scope("measured_form_grid"),"let right=viewport.right().min(ui.clip_rect().right());");
    exact("measured_form_grid_geometry", '{let label_width=preferred.min((body_width-theme::MODAL_FORM_GRID_GAP-minimum_control_width).max(1.0));let value_width=(body_width-label_width-theme::MODAL_FORM_GRID_GAP).max(0.0);(label_width,value_width)}');
    exact("record_modal_grid_run","{ let mut runs = grid . runs . lock ( ) . expect ( \"form runs\" ) ; if let Some ( last ) = runs . last_mut ( ) { if ( last . bounds . left ( ) - bounds . left ( ) ) . abs ( ) <= 0.5 && ( last . next_y - start_y ) . abs ( ) <= 0.5 && last . clip == clip && bounds . top ( ) >= last . bounds . top ( ) { last . bounds . max . y = last . bounds . bottom ( ) . max ( bounds . bottom ( ) ) ; last . next_y = next_y ; return ; } } runs . push ( ModalGridRun { bounds , clip , next_y } ) ; }");
    expect(scope("worksheet_inline_labeled_width"),"label_width+WORKSHEET_CONTACT_LABEL_GAP+control_width");
    expect(scope("worksheet_inline_labeled_control"),"line.spacing_mut().item_spacing.x=WORKSHEET_CONTACT_LABEL_GAP;");
    expect(scope("worksheet_inline_labeled_control"),"paint_modal_grid_dividers(line,&[ModalGridRun{bounds,clip:line.clip_rect(),next_y:rect.bottom()}],WORKSHEET_CONTACT_LABEL_GAP);");
    expect(scope("measured_form_grid"),'paint_modal_grid_dividers(form,&grid.runs.lock().expect("measured form runs"),theme::MODAL_FORM_GRID_GAP);');
    expect(scope("worksheet_labeled_grid"),"worksheet_labeled_grid_with_gap(ui,label_width,theme::MODAL_FORM_GRID_GAP,contents)");
    expect(code,"const WORKSHEET_CONTACT_LABEL_GAP:f32=2.0*theme::SPACE_6+theme::SOFT_DIVIDER_WIDTH;");
    expect(scope("worksheet_contact_labeled_grid"),"worksheet_labeled_grid_with_gap(ui,label_width,WORKSHEET_CONTACT_LABEL_GAP,contents)");
    expect(scope("worksheet_labeled_grid_with_gap"),'paint_modal_grid_dividers(form,&grid.runs.lock().expect("worksheet form runs"),grid.gap);');
    exact("paint_modal_grid_dividers","{ for run in runs { let x = run . bounds . left ( ) + ( gap - theme :: SOFT_DIVIDER_WIDTH ) . max ( 0.0 ) * 0.5 ; let rect = crate :: ui_layout :: geometry :: aligned_rect ( Rect :: from_min_size ( egui :: pos2 ( x , run . bounds . top ( ) ) , Vec2 :: new ( theme :: SOFT_DIVIDER_WIDTH , run . bounds . height ( ) ) ) ) ; let clip = run . clip . intersect ( ui . clip_rect ( ) ) ; if rect . intersect ( clip ) . is_positive ( ) { theme :: paint_form_grid_divider ( & ui . painter ( ) . with_shared_clip ( clip ) , rect ) ; # [ cfg ( test ) ] crate :: ui_test_support :: record_component_geometry ( \"editor grid divider\" , rect , clip , None ) ; } } }");
    exact("modal_section_stack",  '{let grid=modal_label_grid(ui).expect("modal section stack requires a measured form");ui.scope(|form|{modal_master_controlled_spacing(form);let bounds=form.available_rect_before_wrap();let right=grid.right;let content_width=(bounds.right().min(right)-bounds.left()).max(1.0);let result=contents(&mut ModalSectionStack{form:ModalFormStack{ui:form},flow:ModalSectionFlow::default(),content_width,animate_new_question:false});#[cfg(test)] crate::ui_test_support::record_component_geometry("editor section stack",Rect::from_min_max(bounds.min,egui::pos2(bounds.right(),form.min_rect().bottom())),form.clip_rect(),None);result}).inner}' );
    exact("modal_grid_row","{ let grid = modal_label_grid ( ui ) . expect ( \"modal grid row requires section stack\" ) ; let width = grid . label_width ; render_modal_labeled_row ( ui , label , width , Some ( grid ) , control ) }");
    exact("measured_labeled_row",'{let label=label.into();let grid=modal_label_grid(ui);let label_width=if grid.is_none(){measured_form_label_width(ui.ctx(),[label.caption()],label.has_required_gutter()).min((ui.available_width()-theme::SPACE_12-minimum_control_width).max(1.0))}else{0.0};render_modal_labeled_row(ui,label,label_width,grid,control)}');
    exact("render_modal_labeled_row","{ let start_y = ui . cursor ( ) . top ( ) ; let owner_width = grid . as_ref ( ) . map ( | grid | grid . label_width ) ; let control_right = grid . as_ref ( ) . map ( | grid | grid . right . min ( ui . available_rect_before_wrap ( ) . right ( ) ) . min ( ui . clip_rect ( ) . right ( ) ) ) ; let row = ui . horizontal ( | line | { if let Some ( right ) = control_right { let bounds = line . available_rect_before_wrap ( ) ; if bounds . right ( ) > right { line . apply_shared_width ( crate :: ui_layout :: geometry :: CardWidthPolicy :: UpperLimit , ( right - bounds . left ( ) ) . max ( 1.0 ) ) ; } } line . spacing_mut ( ) . item_spacing . x = grid . as_ref ( ) . map_or ( theme :: SPACE_12 , | grid | grid . gap ) ; line . spacing_mut ( ) . interact_size . y = theme :: INPUT_HEIGHT ; let width = owner_width . unwrap_or_else ( || label_width . min ( ( line . available_width ( ) - theme :: SPACE_12 - 60.0 ) . max ( 1.0 ) ) ) ; let label_rect = form_field_label_sized ( line , label , width ) . rect ; line . spacing_mut ( ) . item_spacing . x = theme :: SPACE_8 ; let result = control ( line ) ; ( result , label_rect , line . clip_rect ( ) ) } ) ; let ( result , label_rect , clip ) = row . inner ; if let Some ( grid ) = grid { let x = label_rect . right ( ) ; let bounds = Rect :: from_min_max ( egui :: pos2 ( x , row . response . rect . top ( ) ) , egui :: pos2 ( x , row . response . rect . bottom ( ) ) ) ; record_modal_grid_run ( & grid , bounds , clip , start_y , ui . cursor ( ) . top ( ) ) ; } result }");
    expect(code,"paint_form_grid_divider",1);
    expect(code,"maximum_fixed_form_body_height",1);
    exact("modal_available_body_height","{let fixed=2.0*theme::MODAL_PANEL_PADDING_Y+2.0*theme::FRAME_STROKE_WIDTH+theme::MODAL_HEADER_HEIGHT+theme::MODAL_MASTER_WORKSPACE_GAP+if has_footer{modal_workspace_footer_reserve()}else{0.0};(work_area_height-fixed).max(1.0)}");
    exact("maximum_fixed_form_body_height","{let host_width=width+theme::MODAL_PANEL_PADDING_X-FIXED_FORM_FRAME_RIGHT-theme::MODAL_MASTER_CONTENT_INSET;let body_width=crate::scrollbar::fixed_form_content_width(host_width);let mut required=status_height;let mut started=false;for (rows,combined_height) in sections(body_width){if rows==0{continue;}if started{required+=theme::SECTION_DIVIDER_HEIGHT;}started=true;required+=theme::MODAL_SECTION_TITLE_HEIGHT+combined_height+rows as f32*theme::SPACING;}if started&&status_height>0.0{required+=theme::SPACING;}required.ceil().max(1.0).min(modal_available_body_height(area.height(),true))}");
    expect(scope("fixed_form_editor_window"),".fixed_size(Vec2::new(content_width,height+theme::MODAL_HEADER_HEIGHT+modal_workspace_footer_reserve()+theme::MODAL_MASTER_WORKSPACE_GAP))");
    expect(scope("fixed_form_region"),"self.body_region(|host|crate::scrollbar::fixed_form_viewport(host,id,height,contents))");
  }
  return hits;
}

function maximumFormHeightSelfTest(root){
  const files=["settings_view.rs","settings_layout.rs","popup/mod.rs","theme.rs","checkbox/mod.rs","freight_manager.rs","ui_layout/geometry.rs"];
  const sources=new Map(files.map(file=>[file,readFileSync(resolve(root,"egui-app/src",file),"utf8").replace(/\r\n/g,"\n")]));
  for(const [file,source] of sources)assert.deepEqual(auditMaximumFormHeight(source,file),[],file);
  const mutations=[
    ["settings_view.rs","modal_bounded_content_width(area.width(),724.0)","modal_bounded_content_width(area.width(),if modal.tab==0{724.0}else{664.0})"],
    ["settings_view.rs","dispatch_editor_body_height(ctx,area,width,original.is_some());","dispatch_editor_body_height(ctx,area,width,original.is_some()).min(460.0);"],
    ["settings_view.rs","channel_editor_body_height(ctx,area,width);","channel_editor_body_height(ctx,area,width);let height=570.0;"],
    ["settings_view.rs",'ctx,title,"sender-editor",area,width,height,!busy','ctx,title,"sender-editor",area,width,690.0,!busy'],
    ["settings_view.rs",'workspace,"business-editor-body",height,!busy','workspace,"business-editor-body",height-8.0,!busy'],
    ["settings_layout.rs","let height=transfer_body_height(ctx,area,width,role);","let height=transfer_body_height(ctx,area,width,role).min(670.0);"],
    ["settings_layout.rs","workspace.fixed_form_region(body,height,|form|","workspace.fixed_form_region(body,height+16.0,|form|"],
    ["settings_layout.rs","(7,7.0*theme::INPUT_HEIGHT+address_extra),","(3,3.0*theme::INPUT_HEIGHT+address_extra),"],
    ["settings_layout.rs","field_rows(2), // account and potentially visible legacy catalog","field_rows(1), // account and potentially visible legacy catalog"],
    ["settings_layout.rs","0=>[field_rows(if narrow{15}else{11}),field_rows(4),(0,0.0),(0,0.0)]","0=>[field_rows(6),field_rows(1),(0,0.0),(0,0.0)]"],
    ["freight_manager.rs","|_|[(3,3.0*theme::INPUT_HEIGHT),if editing{(2,2.0*theme::INPUT_HEIGHT)}else{(0,0.0)}]);","|_|[(1,theme::INPUT_HEIGHT)]);"],
    ["settings_layout.rs","const FORM_STATUS_LINE_HEIGHT:f32=theme::SPACE_24;","const FORM_STATUS_LINE_HEIGHT:f32=theme::SPACE_42;"],
    ["settings_layout.rs","fixed_status_slot(body,width,FORM_STATUS_LINE_HEIGHT,message,message,","fixed_status_slot(body,width,42.0,message,message,"],
    ["settings_layout.rs","TransferRole::Account=>((6,tabs+4.0*field+status),[(0,0.0);3])","TransferRole::Account=>((5,tabs+3.0*field+status),[(0,0.0);3])"],
    ["settings_layout.rs","let tabs=transfer_mode_tabs_height(ctx,body_width,role);","let tabs=crate::button::management_tabs_height();"],
    ["settings_layout.rs","crate::button::management_subtabs(ui,&[(existing,!new_mode,true),(new,new_mode,true)])","crate::button::management_tabs(ui,&[(existing,!new_mode,true),(new,new_mode,true)])"],
    ["settings_layout.rs","\"dispatch-transfer-backdrop\",\"dispatch-transfer\",\"dispatch-transfer-body\"","\"dispatch-editor-backdrop\",\"dispatch-editor\",\"dispatch-editor-body\""],
    ["settings_view.rs","settings_layout::transfer_mode_tabs(ui,role,*new_mode)","crate::button::management_tabs(ui,&[])"],
    ["popup/mod.rs","required.ceil().max(1.0).min(modal_available_body_height(area.height(),true))","required.ceil().max(1.0).min(460.0).min(modal_available_body_height(area.height(),true))"],
    ["popup/mod.rs","combined_height+rows as f32*theme::SPACING","combined_height"],
    ["popup/mod.rs","if started&&status_height>0.0{required+=theme::SPACING;}",""],
    ["popup/mod.rs","if started&&status_height>0.0{required+=theme::SPACING;}","if started{required+=theme::SPACING;}"],
    ["settings_layout.rs","theme::ACTION_STANDARD_HEIGHT.max(theme::INPUT_HEIGHT)+theme::SPACING","theme::ACTION_STANDARD_HEIGHT+theme::SPACING"],
    ["theme.rs","pub const MODAL_FORM_GRID_GAP:f32=SPACE_24;","pub const MODAL_FORM_GRID_GAP:f32=SPACE_12;"],
    ["theme.rs","painter.rect_filled(rect,0.0,SUBTLE_BOUNDARY);","painter.rect_filled(rect,0.0,Color32::from_gray(80));"],
    ["popup/mod.rs","paint_modal_grid_dividers(group,&runs,theme::MODAL_FORM_GRID_GAP);",""],
    ["popup/mod.rs","let x=run.bounds.left()+(gap-theme::SOFT_DIVIDER_WIDTH).max(0.0)*0.5;","let x=run.bounds.left()+gap;"],
    ["popup/mod.rs","next_y:rect.bottom()}],WORKSHEET_CONTACT_LABEL_GAP);","next_y:rect.bottom()}],theme::MODAL_FORM_GRID_GAP);"],
    ["popup/mod.rs","record_modal_grid_run(&grid,bounds,clip,start_y,ui.cursor().top());",""],
    ["popup/mod.rs","let right=viewport.right().min(ui.clip_rect().right());","let right=viewport.right();"],
    ["popup/mod.rs","grid.right.min(ui.available_rect_before_wrap().right()).min(ui.clip_rect().right())","ui.available_rect_before_wrap().right()"],
    ["popup/mod.rs","let content_width=(bounds.right().min(right)-bounds.left()).max(1.0);","let content_width=bounds.width();"],
    ["popup/mod.rs","theme::paint_form_grid_divider(&ui.painter().with_shared_clip(clip),rect);",""],
    ["popup/mod.rs","(last.next_y-start_y).abs()<=0.5","(last.next_y-start_y).abs()<=-999.0"],
    ["popup/mod.rs","(last.next_y-start_y).abs()<=0.5","(last.next_y-start_y).abs()<=999.0"],
    ["popup/mod.rs","Vec2::new(theme::SOFT_DIVIDER_WIDTH,run.bounds.height())","Vec2::new(5.0,run.bounds.height())"],
    ["popup/mod.rs","Vec2::new(theme::SOFT_DIVIDER_WIDTH,run.bounds.height())","Vec2::new(theme::SOFT_DIVIDER_WIDTH,run.bounds.height()+50.0)"],
    ["popup/mod.rs","if rect.intersect(clip).is_positive(){","if false&&rect.intersect(clip).is_positive(){"],
    ["popup/mod.rs","egui::pos2(x,row.response.rect.bottom())","egui::pos2(x,row.response.rect.bottom()+50.0)"],
    ["popup/mod.rs","let label_rect=form_field_label_sized(line,label,width).rect;","line.spacing_mut().item_spacing.x=theme::SPACE_12;let label_rect=form_field_label_sized(line,label,width).rect;"],
    ["popup/mod.rs","let clip=run.clip.intersect(ui.clip_rect());","let clip=ui.clip_rect();"],
    ["popup/mod.rs","last.clip==clip&&bounds.top()>=last.bounds.top()","bounds.top()>=last.bounds.top()"],
    ["settings_layout.rs","let (value_width,address_width,_)=measured_editor_value_widths(ctx,body_width,\"dispatch-editor-body\");\n        let checkbox_height=","let (value_width,address_width,_)=(body_width,96.0,0.0);\n        let checkbox_height="],
    ["checkbox/mod.rs","group.apply_shared_width(CardWidthPolicy::Fixed,width);","group.apply_shared_width(CardWidthPolicy::FillAvailable,width);"],
    ["checkbox/mod.rs","let (columns,width,_)=compact_choice_placement(ui.ctx(),ui.style(),ui.available_width(),labels);","let (columns,width,_)=compact_choice_layout(ui.ctx(),ui.style(),ui.available_width(),labels);"],
    ["checkbox/mod.rs","let (columns,width,needs_wrapped_height)=compact_choice_placement(ctx,style,available,labels);","let (columns,width,needs_wrapped_height)=(1,available,false);"],
    ["checkbox/mod.rs","let needs_wrapped_height=columns==1&&(!single_line||width<column);","let needs_wrapped_height=false;"],
    ["checkbox/mod.rs","const COMPACT_CHOICE_COLUMN_GAP:f32=theme::SPACE_8;","const COMPACT_CHOICE_COLUMN_GAP:f32=theme::SPACE_24;"],
    ["checkbox/mod.rs","draw(group,selected,0,1);","draw(group,selected,1,2);"],
    ["settings_layout.rs","crate::checkbox::compact_choice_layout(ctx,&ctx.style(),value_width,&labels).2","80.0"],
    ["settings_layout.rs","1=>[(1,CHANNEL_LOCATION_LIST_HEIGHT),managed,field_rows(2),(0,0.0)]","1=>[field_rows(2),managed,(0,0.0),(0,0.0)]"],
    ["settings_layout.rs",'crate::checkbox::compact_choice_group(line,"dispatch-fulfillment",&mut display_selected,&labels,true);',"crate::checkbox::checkbox(line,&mut selected[0],labels[0],true);"],
    ["settings_layout.rs","let minimum=detail_action_min_at(ctx,style).max(address).max(lookup);","let minimum=detail_action_min_at(ctx,style);"],
    ["settings_layout.rs","let address_extra=input_action_extra_height(value_width,address_width);","let address_extra=input_action_extra_height(value_width,lookup_width);"],
    ["settings_layout.rs","modal_body_pair_with_gap(group,selected,TRANSFER_CHOICE_MIN_PANE_WIDTH,theme::SPACE_24,","modal_body_pair_with_gap(group,selected,100.0,theme::SPACE_24,"],
    ["ui_layout/geometry.rs","width>=2.0*minimum_pane_width+gap","width>=minimum_pane_width+gap"],
    ["checkbox/mod.rs","crate::ui_layout::geometry::pair_fits(","crate::popup::modal_pair_fits("],
    ["checkbox/mod.rs","group.spacing_mut().interact_size.y=COMPACT_CHOICE_ROW_HEIGHT;","group.spacing_mut().interact_size.y=theme::INPUT_HEIGHT;"],
    ["checkbox/mod.rs","group.spacing_mut().item_spacing.y=COMPACT_CHOICE_ROW_GAP;","group.spacing_mut().item_spacing.y=theme::SPACE_12;"],
    ["checkbox/mod.rs","const COMPACT_CHOICE_ROW_HEIGHT:f32=theme::SPACE_24;","const COMPACT_CHOICE_ROW_HEIGHT:f32=theme::INPUT_HEIGHT;"],
    ["checkbox/mod.rs","const COMPACT_CHOICE_ROW_GAP:f32=theme::SPACE_4;","const COMPACT_CHOICE_ROW_GAP:f32=theme::SPACE_12;"],
    ["checkbox/mod.rs","rows as f32*COMPACT_CHOICE_ROW_HEIGHT","rows as f32*theme::INPUT_HEIGHT"],
    ["checkbox/mod.rs","rows.saturating_sub(1) as f32*COMPACT_CHOICE_ROW_GAP","rows.saturating_sub(1) as f32*theme::SPACE_12"],
    ["checkbox/mod.rs","if labels.is_empty(){return (1,0.0,0.0);}",""],
    ["checkbox/mod.rs","group.style_mut().wrap_mode=Some(egui::TextWrapMode::Wrap);",""],
    ["checkbox/mod.rs","let group_id=ui.make_persistent_id((\"compact-choice-group\",id));","let group_id=ui.next_auto_id();"],
    ["checkbox/mod.rs","egui::UiBuilder::new().id(group_id.with(index))","egui::UiBuilder::new().id_salt(group_id.with(index))"],
    ["checkbox/mod.rs","egui::UiBuilder::new().id(group_id.with(index))","egui::UiBuilder::new().id(group_id.with(0))"],
    ["checkbox/mod.rs","let row_id=ui.make_persistent_id((\"checkbox-list-row\",id));","let row_id=ui.next_auto_id();"],
    ["checkbox/mod.rs","egui::UiBuilder::new().id(row_id)","egui::UiBuilder::new().id_salt(row_id)"],
    ["settings_layout.rs","compact_choice_group(line,\"dispatch-fulfillment\",&mut display_selected","compact_choice_group(line,line.next_auto_id(),&mut display_selected"],
    ["checkbox/mod.rs","let text_width=(width-spacing.icon_width-spacing.icon_spacing).max(0.0);","let text_width=width;"],
    ["checkbox/mod.rs","let columns=if single_line&&labels.len()>1&&","let columns=if labels.len()>1&&"],
    ["checkbox/mod.rs","base+labels.iter().map(|label|compact_choice_wrapped_row_height(ctx,style,width,label)\n            -COMPACT_CHOICE_ROW_HEIGHT).sum::<f32>()","base"],
    ["checkbox/mod.rs","egui::text::TextWrapping::from_wrap_mode_and_width(egui::TextWrapMode::Wrap,text_width)","egui::text::TextWrapping::no_max_width()"],
    ["checkbox/mod.rs","single_line&=galley.rows.len()<=1&&galley.size().y<=COMPACT_CHOICE_ROW_HEIGHT;","single_line=true;"],
    ["checkbox/mod.rs","if *checked&&enabled&&ui.is_enabled(){","if false&&*checked&&enabled&&ui.is_enabled(){"],
    ["checkbox/mod.rs","ui.add_enabled(enabled,egui::Checkbox::new(checked,crate::typography::form_control_label(label)))","ui.add_enabled(true,egui::Checkbox::new(checked,crate::typography::form_control_label(label)))"],
    ["checkbox/mod.rs","let clip=cell.intersect(vertical_area).intersect(ui.clip_rect());","let clip=ui.clip_rect();"],
    ["checkbox/mod.rs","row.scope_builder(egui::UiBuilder::new().id(row_id),|cell|{","row.scope_builder(egui::UiBuilder::new().id(0),|cell|{"],
    ["checkbox/mod.rs","ui.set_style(original_style);",""],
    ["checkbox/mod.rs","if !enabled {\n        builder=builder.disabled();","if false {\n        builder=builder.disabled();"],
    ["checkbox/mod.rs",".id_salt(id)\n        .aligned_max_rect(rect)",".id_salt(0)\n        .aligned_max_rect(rect)"],
    ["checkbox/mod.rs","control.restrict_shared_clip(clip);","control.restrict_shared_clip(ui.clip_rect());"],
    ["checkbox/mod.rs","checkbox(cell,checked,label,enabled)\n            }).inner","checkbox(cell,checked,label,true)\n            }).inner"],
    ["checkbox/mod.rs","vertical_area.height().min(theme::INPUT_HEIGHT)","vertical_area.height()"],
    ["checkbox/mod.rs","crate::floating_notice::remember_response(ui.ctx(),&response);",""],
    ["checkbox/mod.rs","if response.changed(){ui.ctx().request_repaint();}","if false{ui.ctx().request_repaint();}"],



  ];
  for(const [file,before,after] of mutations){
    const source=sources.get(file);
    assert.equal(source.split(before).length,2,"ambiguous height mutation "+before);
    assert.ok(auditMaximumFormHeight(source.replace(before,after),file).length>0,"height bypass escaped: "+before);
  }
  assert.ok(auditMaximumFormHeight("fn fake(){popup::maximum_fixed_form_body_height(area,width,0.0,draw);}","new_screen.rs").length>0);
  const pairBypasses=[["settings_layout.rs","\nfn unpaired_renderer(){crate::checkbox::compact_choice_group(ui,\"other\",values,labels,true);}\n"],["settings_layout.rs","\nfn unpaired_measure(){crate::checkbox::compact_choice_layout(ctx,style,width,labels);}\n"],["popup/mod.rs","\nfn unreviewed_renderer(){crate::checkbox::compact_choice_group(ui,\"other\",values,labels,true);}\n"],["freight_manager.rs","\nfn unreviewed_measure(){crate::checkbox::compact_choice_layout(ctx,style,width,labels);}\n"]];
  for(const [file,append] of pairBypasses)
    assert.ok(auditMaximumFormHeight(sources.get(file)+append,file).length>0,"unpaired compact choice consumer: "+file);
  for(const [name,source] of [
    ["render",'fn other(){checkbox::compact_choice_group(ui,"other",values,labels,true);}'],
    ["measure",'fn other(){checkbox::compact_choice_layout(ctx,style,width,labels);}'],
  ])assert.ok(auditMaximumFormHeight(source,"new_screen.rs").length>0,"unpaired new screen "+name);
  console.log("MAX_FORM_HEIGHT_MUTATION_SELFTEST",JSON.stringify({rejected:mutations.length+1+pairBypasses.length+2}));
}

// SHD: preserve explicit non-structural text roles; structural headings
// have one paint owner and no local opt-out. Counts protect the existing
// compact data/card exceptions; semantic audits still govern new screens.

function auditMeasuredFormOwnership(source,file){
  const hits=[];
  const values=contractValues(source);
  for(const obsolete of ["MODAL_FORM_LABEL_WIDTH","MODAL_FORM_WIDE_LABEL_WIDTH","modal_labeled_row_with_width","modal_grid_geometry"]){
    if(values.includes(obsolete))hits.push({line:1,rule:"obsolete fixed form label width: "+obsolete});
  }
  if(/measured_form_grid\s*\(\s*\w+\s*,\s*\d/.test(values.join(" ")))
    hits.push({line:1,rule:"the measured grid may not receive a fixed preferred label width"});

  const expect=(pattern,rule)=>{if(contractCount(values,pattern)!==1)hits.push({line:1,rule});};
  if(file==="settings_layout.rs"){
    expect("let preferred=editor_label_width(form.ctx(),id);","settings form must measure the whole popup, not the active section");
    expect("measured_form_grid(form,preferred,minimum,|form|","settings form must use the measured grid owner");
    expect("measured_form_grid_geometry(body_width,minimum,editor_label_width(ctx,id))","maximum height and live form must use the same measured labels");
  }
  if(file==="client_manager.rs"){
    expect("CLIENT_EDITOR_LABELS.iter().copied(),true","client grid must size all approved fixed labels independently of historical business-account values");
    expect("measured_form_grid(ui,preferred,100.0,|form|","client popup must have one measured label grid");
  }
  const measuredPopups={"alias_manager.rs":1,"brand_manager.rs":1,"category_manager.rs":3,"item_editor.rs":1,"product_manager.rs":3,
    "license_client.rs":1,"december_bando_migration.rs":1,"main.rs":1};
  if(measuredPopups[file]&&contractCount(values,"crate::popup::measured_form_grid(")!==measuredPopups[file])
    hits.push({line:1,rule:"label-input popup must retain its measured form grid"});
  // A normal labeled form value must not acquire a prose/compact font by
  // passing arbitrary RichText into the shared row callback. Limit this
  // check to the actual row invocation, never surrounding narrative text.
  const formRows=new Set(["modal_labeled_row","modal_grid_row","worksheet_labeled_grid_row","worksheet_inline_labeled_control"]);
  for(let i=0;i+1<values.length;i++){
    if(!formRows.has(values[i])||values[i+1]!=="("||values[i-1]==="fn")continue;
    let depth=1,end=i+2;
    for(;end<values.length&&depth>0;end++){
      if(values[end]==="(")depth++;
      else if(values[end]===")")depth--;
    }
    if(depth!==0)continue;
    const row=values.slice(i+2,end-1);
    for(const wrong of ["body","body_font","caption","table_cell","status"]){
      if(contractCount(row,"typography::"+wrong+"(")>0)
        hits.push({line:1,rule:"normal form row must use the shared 16pt control/value role, not typography::"+wrong});
    }
  }
  if(values.includes("FONT_FIELD_LABEL")||contractCount(values,"typography::table_cell(")>0||contractCount(values,"CategoryPathFont::Body")>0)
    hits.push({line:1,rule:"obsolete ambiguous font role; use semantic compact secondary text, actual table or form-control owner"});
  if(file==="input/mod.rs"){
    expect("typography::form_input_margin_for_font(ui,font.clone(),typography::form_input_text_margin())","form editor padding must depend on font only, never input text");
  }
  if(file==="typography.rs"){
    expect('LayoutJob::simple_singleline("Ag09".to_owned(),font,Color32::PLACEHOLDER)',"native form calibration must use a fixed reference string");
    expect("control_galley_baseline(&galley)-galley.size().y*0.5","shared font reference must use the baseline, not visible glyph bounds");
  }
  if(file==="button/mod.rs"){
    expect("typography::control_text_baseline_y(ui,layout.response.rect.height(),&galley)","button captions must not shift vertically when wording changes");
  }
  if(file==="category_tree/mod.rs"){
    expect("typography::control_text_baseline_y(ui,rect.height(),&name_galley)","tree name must retain fixed baseline");
    expect("typography::control_text_baseline_y(ui,rect.height(),&summary_galley)","tree summary must retain fixed baseline");
  }
  if(file==="composite_client.rs"){
    expect("typography::control_text_baseline_y(ui,rect.height(),&galley)","chooser text must retain fixed baseline");
  }
  if(file==="table/mod.rs"){
    expect("origin.y+=y_adjust.unwrap_or(0.0)","editable table read text must match the fixed native editor line box");
  }
  if(file==="ui_primitives.rs"){
    expect("typography::management_control_text_galley(ui,text,ink)","read-only form value must use shared 16pt control galley");
    expect("typography::control_text_baseline_y(ui,rect.height(),&shown)","read-only form value must retain the common fixed baseline");
    expect("overflow_tooltip(response,overflow,text)","read-only form value must preserve full text on overflow");
  }
  if(file==="popup/mod.rs"){
    const code=contractValues(source);
    const heading=contractRange(code,"fn modal_section_heading","pub(crate) fn modal_master_body_section");
    const headingRule="crate::ui_primitives::section_divider_symmetric(ui,theme::SECTION_DIVIDER_GAP);";
    if(contractCount(heading,"crate::ui_primitives::section_title(ui,title);"+headingRule)!==1||
       contractCount(heading,"section_divider_symmetric(")!==1){
      hits.push({line:1,rule:"shared popup heading must paint exactly one symmetric divider after its title"});
    }
    for(const [name,next] of [
      ["pub(crate) fn modal_master_body_section","fn modal_section_frame"],
      ["pub(crate) fn modal_section_measured","pub(crate) fn modal_parallel_sections"],
      ["pub(crate) fn modal_parallel_sections","pub(crate) fn modal_master_controlled_spacing"],
    ]){
      const body=contractRange(code,name,next);
      if(contractCount(body,"modal_section_heading(")!==1)hits.push({line:1,rule:"boxed and table sections must use the shared heading with its divider"});
      for(const rule of ["section_divider","section_divider_symmetric","soft_divider","soft_rule"]){
        if(body.includes(rule))hits.push({line:1,rule:"boxed or table subheading cannot draw a second horizontal line"});
      }
    }
    expect("typography::field_label_galley_at(ctx,label).size().x","form width must measure the rendered label font");
    expect("with_tag_value(MODAL_LABEL_GRID_TAG,grid.clone())","measured grid must reach descendant modal rows");
  }
  return hits;
}
function measuredFormOwnershipSelfTest(){
  const valid='fn render(){let preferred=editor_label_width(form.ctx(),id);measured_form_grid(form,preferred,minimum,|form|{});measured_form_grid_geometry(body_width,minimum,editor_label_width(ctx,id));}';
  assert.equal(auditMeasuredFormOwnership(valid,"settings_layout.rs").length,0);
  assert.ok(auditMeasuredFormOwnership("fn render(){modal_labeled_row_with_width(ui,label,112.0,draw);}","settings_view.rs").length>0);
  assert.ok(auditMeasuredFormOwnership("fn render(){measured_form_grid(ui,128.0,60.0,draw);}","settings_view.rs").length>0);
  assert.ok(auditMeasuredFormOwnership(valid.replace("editor_label_width(form.ctx(),id)","128.0"),"settings_layout.rs").length>0);
  assert.ok(auditMeasuredFormOwnership(valid.replace("measured_form_grid(form,preferred,minimum","custom_form(form,preferred,minimum"),"settings_layout.rs").length>0);
  const aligned='fn draw(){let preferred=measure();crate::popup::measured_form_grid(ui,preferred,60.0,|ui|{crate::popup::modal_grid_row(ui,label,|row|{crate::ui_primitives::form_value(row,value);});});}';
  assert.equal(auditMeasuredFormOwnership(aligned,"license_client.rs").length,0);
  assert.ok(auditMeasuredFormOwnership(aligned.replace("measured_form_grid","old_form"),"license_client.rs").length>0);
  assert.ok(auditMeasuredFormOwnership(aligned.replace("crate::ui_primitives::form_value(row,value)","row.label(typography::body(value))"),"license_client.rs").length>0);
  assert.equal(auditMeasuredFormOwnership('fn draw(){ui.label(typography::body(description));}'+aligned,"license_client.rs").length,0);
  assert.ok(auditMeasuredFormOwnership('fn draw(){let token=FONT_FIELD_LABEL;}',"some_screen.rs").length>0);
  const divider="crate::ui_primitives::section_divider_symmetric(ui,theme::SECTION_DIVIDER_GAP);";
  const heading="fn modal_section_heading(ui:&mut Ui,title:&str){crate::ui_primitives::section_title(ui,title);"+divider+"}";
  const skeleton=heading+"pub(crate) fn modal_master_body_section(){modal_section_heading(ui,title);}fn modal_section_frame(){}"+
    "pub(crate) fn modal_section_measured(){modal_section_heading(ui,title);}"+
    "pub(crate) fn modal_parallel_sections(){modal_section_heading(ui,title);}"+
    "pub(crate) fn modal_master_controlled_spacing(){}"+
    "fn measured(){typography::field_label_galley_at(ctx,label).size().x;with_tag_value(MODAL_LABEL_GRID_TAG,grid.clone());}";
  assert.equal(auditMeasuredFormOwnership(skeleton,"popup/mod.rs").length,0);
  for(const replacement of ["",divider+divider]){
    assert.ok(auditMeasuredFormOwnership(skeleton.replace(divider,replacement),"popup/mod.rs").length>0);
  }
}
function auditSectionTitle(source,file){
  const tokens=productionTokens(source),v=tokens.map(t=>t.v),code=tokens.map(t=>t.literal??t.v);
  const hits=[],flag=rule=>hits.push({line:1,rule:"section title ownership: "+rule});
  const allowed={"typography.rs":1,"card/mod.rs":2,"settings_layout.rs":1,
    "freight_manager.rs":2,"order_history_detail.rs":2,"daily_settlement_manager.rs":2,
    // Plain inner headings in the template, product and greeting panes.
    "automatic_message_manager.rs":13,"excel_manager.rs":1,"navigation.rs":1,
    "main.rs":2,"popup/mod.rs":1};
  const count=name=>v.filter(t=>t===name).length;
  if(count("section_heading")!==(allowed[file]??0))flag("unreviewed bare section text role");
  if(count("structural_section_heading")!==(["typography.rs","ui_primitives.rs"].includes(file)?1:0))
    flag("structural text must remain inside its shared renderer");
  if(file==="ui_primitives.rs"){
    const expect=pattern=>{if(contractCount(code,pattern)!==1)flag("renderer requires "+pattern);};
    expect("pub(crate) fn section_title<'a>(ui:&mut Ui,title:impl Into<FormLabel<'a>>)");
    expect("accented_title_content(row,width,title.text,None);");
    expect("accented_title_content(ui,width,title,count);");
    expect('row.add(truncated_label(typography::caption(&format!("{count}개"))))');
    expect("let accent_width=3.0_f32.min(width);");
    expect("row.spacing_mut().item_spacing.x=10.0_f32.min((width-accent_width).max(0.0));");
    expect("row.shared_allocate_exact_size(Vec2::new(accent_width,theme::MODAL_SECTION_TITLE_HEIGHT),Sense::hover());");
    expect("row.add(truncated_label(typography::structural_section_heading(title)));");
    expect("row.painter().rect_filled(accent,0.0,theme::text_ink(theme::TextRole::Label,theme::TextState::Normal));");
  }
  if(file==="popup/mod.rs"&&contractCount(code,"crate::ui_primitives::section_title(ui,title);")!==1)
    flag("boxed/parallel/master section heading must share the renderer");
  // A settings card title is not a structural subheading. Lock the only
  // two approved callers, not the previous ambiguous heading adapter.
  const pairs=delimiterPairs(v),scopes=functionScopes(v,pairs);
  for(let i=0;i<v.length;i++){
    if(v[i]==="heading"&&v[i-2]==="settings_help"&&v[i-1]==="::")
      flag("retired settings heading path");
    if(v[i]==="settings_card_title"){
      const valid=(file==="ui_primitives.rs"&&v[i-1]==="fn")||
        (file==="settings_help.rs"&&scopes[i]==="card_heading"&&v[i-2]==="ui_primitives"&&v[i-1]==="::");
      if(!valid)flag("settings accented title must use the shared card heading");
    }
    if(v[i]==="card_heading"){
      const valid=(file==="settings_help.rs"&&v[i-1]==="fn")
        ||(v[i-2]==="settings_help"&&v[i-1]==="::"&&
          file==="settings_layout.rs"&&scopes[i]==="card_header");
      if(!valid)flag("card-only title cannot render a structural section");
    }
  }
  if(file==="settings_layout.rs"){
    const expect=pattern=>{if(contractCount(code,pattern)!==1)flag("transfer stack requires "+pattern);};
    expect("body.add_enabled_ui(enabled,|form|crate::popup::modal_section_stack(form,draw)).inner");
    expect("form.section(role.sections().0,|content|{");
    expect("form.section(title,|content|{");
    expect("form.section(role.sections().4,draw)");
    if(count("stage")!==0)flag("retired duplicate transfer stage");
    for(let i=0;i<v.length;i++){
      if(["transfer_form","transfer_summary","transfer_choices","transfer_target"].includes(scopes[i])&&
         ["section_title","section_heading","section_divider","section_divider_symmetric","heading","card_heading"].includes(v[i])
         &&v[i+1]==="("&&!(scopes[i]==="transfer_summary"&&v[i]==="section_heading"&&v[i-2]==="typography"))
        flag("transfer sections must delegate chrome to the canonical stack");
    }
  }
  return hits;
}
// NAV-F: one resting group and one owner of tab roles.
function auditNavigationStrip(source,file){
  const tokens=productionTokens(source),v=tokens.map(t=>t.v),code=tokens.map(t=>t.literal??t.v);
  const hits=[],flag=rule=>hits.push({line:1,rule:"navigation strip ownership: "+rule});
  if(file==="button/mod.rs"){
    for(const pattern of ["theme::navigation_strip_frame().show(ui,|content|{","action_with_min_width(bar,title,role,*enabled,width)","navigation_strip(slot,labels,NavigationStripKind::Main,false)","navigation_strip(ui,labels,NavigationStripKind::Management,labels.len()>2)","navigation_strip(ui,labels,NavigationStripKind::Page,false)","navigation_strip(ui,labels,NavigationStripKind::Management,true)"])
      if(contractCount(code,pattern)!==1)flag("shared renderer requires "+pattern);
    if(contractCount(code,"let width=if wrap&&labels.len()>2&&matches!(kind,NavigationStripKind::Management){navigation_intrinsic_width(bar,title,ButtonRole::ManagementTab).max(navigation_intrinsic_width(bar,title,ButtonRole::ActiveManagementTab))}else{navigation_intrinsic_width(bar,title,role)};")!==1)
      flag("wrapped management tabs must use one footprint irrespective of which tab is active");
    if(contractCount(code,"crate::ui_layout::geometry::fixed_detached_row(ui,size,egui::Layout::top_down(egui::Align::Min),|slot|navigation_strip(slot,labels,NavigationStripKind::Main,false)).1")!==1)
      flag("main strip must occupy the centered fixed header footprint");
  }else if(file==="theme.rs"){
    if(contractCount(code,"Frame::new().fill(RAISED).corner_radius(CONTROL_RADIUS).inner_margin(egui::Margin::same(NAVIGATION_STRIP_INSET))")!==1)flag("missing common resting strip");
  }else if(file!=="highlight/mod.rs"){
    const roles=new Set(["Navigation","ActiveNavigation","ManagementTab","ActiveManagementTab","ActivePageTab"]);
    for(let i=0;i<v.length;i++)if(roles.has(v[i])&&v[i-1]==="::"&&v[i-2]==="ButtonRole")flag("direct tab role outside shared button owner");
    if(v.includes("navigation_strip_frame"))flag("strip frame cannot be recreated by consumer");
  }
  // The layout role owns the primitive; business actions in its caller do
  // not belong to a navigation geometry contract.
  if(file!=="button/mod.rs"){
    const owners={
      "popup/mod.rs":{management_tabs:"navigation_tabs"},
      "ui_layout.rs":{page_tabs:"management_page_header"},
      "settings_layout.rs":{management_subtabs:"transfer_mode_tabs"},
      "automatic_message_manager.rs":{management_subtabs:"show"},
      "main.rs":{intake_method_tabs:"source_section",main_navigation_tabs:"top_bar"}
    };
    const approved=owners[file]||{};
    const symbols=new Set(["management_tabs","page_tabs","management_subtabs","main_navigation_tabs","intake_method_tabs"]);
    const found=new Map();
    if(Object.keys(approved).length||v.some(x=>symbols.has(x))){
      const scopes=functionScopes(v,delimiterPairs(v));
      for(let i=0;i<v.length;i++){
        const symbol=v[i];
        if(!symbols.has(symbol))continue;
        if(scopes[i]!==approved[symbol]||v[i+1]!=="(")
          flag("raw navigation primitive outside its approved layout role: "+symbol);
        found.set(symbol,(found.get(symbol)||0)+1);
      }
      for(const symbol of Object.keys(approved))
        if(found.get(symbol)!==1)flag("layout role requires one shared navigation call: "+symbol);
    }
  }
  if(file==="theme.rs"&&contractCount(code,"pub const MODAL_MASTER_WORKSPACE_GAP: f32 = SPACE_12;")!==1)
    flag("modal workspace gap must remain 12pt");
  if(file==="main.rs"&&contractCount(code,"crate::button::main_navigation_tabs(bar,&tabs)")!==1)flag("main navigation must consume common strip");
  const pages=new Set(["product_manager.rs","freight_manager.rs","client_manager.rs","excel_manager.rs",
    "settings_view.rs","order_history_manager.rs","daily_settlement_manager.rs"]);
  if(pages.has(file)){
    if(v.filter(x=>x==="management_page_header").length!==1)flag("management page header must be shared");
    if(v.includes("MANAGEMENT_TITLE_TAB_GAP")||v.includes("MANAGEMENT_HEADER_CONTENT_GAP")||v.includes("MANAGEMENT_TITLE_TOP_INSET"))
      flag("header gap belongs to shared management header");
    if(v.includes("management_page_title_top_gap")||v.includes("freight_top_content")||v.includes("page_heading"))
      flag("page-specific title geometry is forbidden");
  }
  if(file==="ui_layout.rs"){
    for(const pattern of ["management_page_title_top_gap(ui);","ui.add_space(theme::MANAGEMENT_TITLE_TAB_GAP);","ui.add_space(theme::MANAGEMENT_HEADER_CONTENT_GAP);","fixed_row(top,Vec2::new(width,theme::ACTION_STANDARD_HEIGHT),Layout::left_to_right(Align::Center),|heading|{",
      "scroll_area(ScrollAxes::Horizontal).id_salt((\"management-page-tabs\",title))",
      ".show(top,|tabs|crate::button::page_tabs(tabs,labels)).inner"])
      if(contractCount(code,pattern)!==1)flag("shared management header requires "+pattern);
  }
  return hits;
}
function navigationStripSelfTest(){
  assert.ok(auditNavigationStrip("fn render(){button::management_tabs(ui,labels);}","new_screen.rs").length>0);
  assert.ok(auditNavigationStrip("fn render(){button::management_subtabs(ui,labels);}","new_screen.rs").length>0);
  assert.ok(auditNavigationStrip("fn render(){use crate::button::management_tabs as local_tabs;local_tabs(ui,labels);}","new_screen.rs").length>0);
  assert.ok(auditNavigationStrip("fn render(){button::action(ui,title,ButtonRole::Navigation,true);}","new_screen.rs").length>0);
  assert.ok(auditNavigationStrip("fn render(){theme::navigation_strip_frame();}","new_screen.rs").length>0);
  assert.ok(auditNavigationStrip("fn main_navigation_tabs(){}","button/mod.rs").length>0);
  const intake="fn top_bar(){crate::button::main_navigation_tabs(bar,&tabs);} fn source_section(){if let Some(index)=crate::button::intake_method_tabs(intake,&labels){if let Some(method)=IntakeMethod::ALL.get(index){self.intake_method=*method;}}}";
  assert.deepEqual(auditNavigationStrip(intake,"main.rs"),[]);
  assert.deepEqual(auditNavigationStrip(intake.replace("self.intake_method=*method;","self.apply_method(method);"),"main.rs"),[]);
  assert.ok(auditNavigationStrip(intake.replace("crate::button::intake_method_tabs(intake,&labels)","alias(intake,&labels)")+" use crate::button::intake_method_tabs as alias;","main.rs").length>0);
  assert.ok(auditNavigationStrip(intake.replace("fn source_section","fn other_modal"),"main.rs").length>0);
  assert.ok(auditNavigationStrip(intake+" fn other_modal(){crate::button::management_subtabs(ui,labels);}","main.rs").length>0);
}
function sectionTitleSelfTest(){
  assert.equal(auditSectionTitle("fn render(){crate::ui_primitives::section_title(ui,title);}","new_screen.rs").length,0);
  assert.ok(auditSectionTitle("fn render(){ui.label(typography::section_heading(title));}","new_screen.rs").length>0);
  assert.ok(auditSectionTitle("fn render(){ui.label(typography::structural_section_heading(title));}","new_screen.rs").length>0);
  assert.ok(auditSectionTitle("fn render(){ui.label(typography::section_heading(title));}","client_manager.rs").length>0);
  assert.ok(auditSectionTitle("fn section_title(ui:&mut Ui,title:&str){}","ui_primitives.rs").length>0);
  assert.ok(auditSectionTitle("fn render(){settings_help::heading(ui,title);}","new_screen.rs").length>0);
  assert.ok(auditSectionTitle("fn render(){settings_help::card_heading(ui,title);}","new_screen.rs").length>0);
  assert.ok(auditSectionTitle("fn stage(){settings_help::card_heading(ui,title);}","settings_layout.rs").length>0);
}

function enforcementPolicySelfTest(){
  const review=[];
  const form="fn show_business_modal(){popup::fixed_form_editor_window(ctx,title,id,area,width,height,true,|workspace|{settings_layout::editor_sections(workspace,id,height,true,true,state,render);settings_layout::business_lookup_controls(ui,number,lookup);permissions.draw(ui,blocked);});}";
  const formHits=source=>auditComposite(source,"settings_view.rs",false,[]).filter(hit=>hit.rule.includes("show_business_modal"));
  assert.equal(formHits(form).length,0);
  assert.ok(formHits(form.replace("settings_layout::business_lookup_controls(ui,number,lookup);","")).length>0);
  assert.ok(formHits(form.replace("fixed_form_editor_window","modal_editor_workspace")).length>0);
  assert.ok(formHits(form.replace("editor_sections","scroll_region")).length>0);
  assert.ok(formHits(form.replace("settings_layout::","other::")).length>0);
  assert.ok(formHits(form.replace("render);","render);ui.set_clip_rect(rect);")).length>0);
  assert.ok(formHits(form.replace("render);","render);scrollbar::scroll_area(axes);")).length>0);
  assert.ok(auditComposite("fn show_future_modal(){popup::modal_editor_workspace(ui,title,close,true,render);}",
    "settings_view.rs",false,[]).some(hit=>hit.rule.includes("new settings modal requires")));
  assert.ok(auditComposite("fn show(){scrollbar::fixed_form_viewport(ui,id,height,render);}",
    "future_screen.rs",false,[]).some(hit=>hit.rule.includes("fixed form viewport must be called")));
  assert.ok(auditComposite("fn legacy(){table::registry_detail_row(ui,rect,cell,id,true);}","future_screen.rs",false,[]).some(hit=>hit.rule.includes("retired detail chevron")));
  const registry='fn show_catalog_registry(){settings_registry::show(ui,settings_registry::Role::Catalog);settings_registry::detail_rows(ui,settings_registry::Role::Catalog,"settings-catalog-groups",["상품군 이름"]);}';
  const registryHits=source=>auditComposite(source,"settings_catalog.rs",false,[]).filter(hit=>hit.rule.includes("show_catalog_registry"));
  assert.equal(registryHits(registry).length,0);
  assert.ok(registryHits(registry.replace("detail_rows","rows")).length>0);
  assert.ok(registryHits(registry.replace("Role::Catalog);settings_registry::detail_rows","Role::Account);settings_registry::detail_rows")).length>0);
  assert.ok(registryHits(registry.replace('"상품군 이름"','"상품군 이름",""')).length>0);
  assert.ok(registryHits(registry.replace("detail_rows","actions")).length>0);
  assert.equal(auditCardWidths("fn apply_shared_width(){ui.set_width(width);ui.set_width(other);}","ui_layout/geometry.rs",review).length,0);
  assert.equal(auditCardWidths("fn screen(){ui.set_width(width);}","screen.rs",review).length,1);
  const unrelated="fn unrelated(){}";
  assert.equal(auditComposite(unrelated,"screen.rs",false,review).length,0);
  assert.deepEqual(auditComposite(unrelated,"composite_reception.rs",false,review).map(hit=>hit.rule).sort(),[
    "missing composite contract: composite_reception.rs:reception_item_money_row requires reception_item_row_inner (0/1)",
    "missing composite contract: composite_reception.rs:reception_freight_money_row_with_requirement requires reception_item_row_inner (0/1)",
    "missing composite contract: composite_reception.rs:reception_item_row_inner requires button::remove_at (0/1)",
    "missing composite contract: composite_reception.rs:reception_item_row_inner requires table::reception_item_value (0/1)",
    "missing composite contract: composite_reception.rs:reception_item_row_inner requires table::editable_cell_hit (0/3)",
    "missing composite contract: composite_reception.rs:reception_item_row_inner requires table::reception_item_row_layout (0/1)"
  ].sort());
  assert.equal(auditComposite(receptionItemRowFixture+" "+unrelated,"composite_reception.rs",false,review).length,0);
  assert.equal(auditHighlight("fn show(){painter.rect_filled(r,0.0,theme::selected_palette().fill);}","screen.rs",false).length,1);
  assert.equal(visibilityContractViolations("","checkbox/mod.rs").length,0);
}

// CT-04: lexical production contracts formerly checked only after Rust
// compilation. Keep literal values separate from the general UI heuristics.
function contractValues(source){
  return productionTokens(source).map(t=>t.literal??t.v);
}
function contractCount(values,pattern){
  const want=contractValues(pattern);
  if(!want.length)throw Error("Empty UI contract");
  let count=0;
  for(let i=0;i+want.length<=values.length;i++)
    if(want.every((token,j)=>values[i+j]===token))count++;
  return count;
}
function contractRange(values,start,end){
  const a=contractValues(start),b=contractValues(end);
  const at=(p,from)=>values.findIndex((_,i)=>i>=from&&p.every((token,j)=>values[i+j]===token));
  const first=at(a,0);
  if(first<0||at(a,first+1)>=0)throw Error("Missing/ambiguous contract start: "+start);
  const last=at(b,first+a.length);
  if(last<0)throw Error("Missing contract end: "+end);
  return values.slice(first+a.length,last);
}

/* TUI-G01~07: full and selected CT-04-C runs require actual table calls.
 * Derive the required source set from the contracts, not a parallel list. */
function requiredTableContractFiles(){
  return new Set([...Object.keys(tableContracts),...Object.keys(tableOwnerContracts)].map(scope=>scope.split(":")[0]));
}
// A table source is tokenized once per immutable source snapshot. Keep
// qualified inherent impl ownership separate from bare function names.
const tableImplOwners=new Set(["TableBody","TableScrollOutput","TableGeometry","GridEdgeCapture","ReceptionInlineRail"]);
function tableParse(source,file,tokens=productionTokens(source)){
  const code=tokens.map(t=>t.v),values=tokens.map(t=>t.literal??t.v);
  const pairs=delimiterPairs(values),scopes=functionScopes(values,pairs);
  const implRanges=[];
  if(file==="table/mod.rs"){
    for(let i=0;i<values.length;i++){
      if(values[i]!=="impl")continue;
      let j=i+1;
      if(values[j]==="<")j=afterAngles(values,pairs,j);
      if(j<0||!tableImplOwners.has(values[j]))continue;
      const name=values[j++];
      if(values[j]==="<")j=afterAngles(values,pairs,j);
      if(j>=0&&values[j]==="{"&&pairs.has(j))implRanges.push({name,start:j,end:pairs.get(j)});
    }
  }
  const owners=[],indices=new Map(),bodies=new Map(),segments=new Map();
  let range=0,last="";
  for(let i=0;i<values.length;i++){
    while(range<implRanges.length&&i>implRanges[range].end)range++;
    const imp=implRanges[range],name=scopes[i];
    const owner=name&&imp&&i>imp.start&&i<imp.end?imp.name+"::"+name:name;
    owners.push(owner);
    if(owner){
      if(!indices.has(owner)){indices.set(owner,[]);bodies.set(owner,[]);}
      indices.get(owner).push(i);bodies.get(owner).push(values[i]);
      if(last!==owner)segments.set(owner,(segments.get(owner)||0)+1);
    }
    last=owner;
  }
  return {tokens,code,values,pairs,owners,indices,bodies,segments};
}
function tableOwnerMatches(owner,onlyOwner){return onlyOwner===null||owner===onlyOwner;}
const allTableCallContracts={...tableContracts,...tableOwnerContracts};
// Only call obligations are evaluated here. Do not run the whole general UI
// audit again. The same context drives the diagnostic counts and fingerprints.
function auditTableCallCounts(ctx,file,onlyOwner=null){
  const v=ctx.code,counts=new Map(),hits=[];
  const contracts=Object.entries(allTableCallContracts).filter(([scope])=>scope.startsWith(file+":")&&tableOwnerMatches(scope.slice(file.length+1),onlyOwner));
  const patterns=new Map(contracts.map(([scope,entries])=>[scope.slice(file.length+1),Object.keys(entries).map(name=>[name,(name.startsWith(".")?". "+name.slice(1)+" (":name.includes("::")?name.replace("::"," :: ")+" (":name+" (").split(" ")])]));
  const add=(owner,name)=>{const key=file+":"+owner+":"+name;counts.set(key,(counts.get(key)||0)+1);};
  const match=(i,want)=>want.every((x,j)=>v[i+j]===x);
  for(const [owner,entries] of patterns){
    for(const i of ctx.indices.get(owner)??[]){
      if((v[i]==="table"||(v[i]==="components"&&!tableOnlyCalls.has(v[i+2]))||
          (v[i]==="card"&&v[i+2]==="paint_shipment_detail_surface")||
          (v[i]==="composite_client"&&["management_row","management_row_with_tags"].includes(v[i+2])))&&v[i+1]==="::"&&v[i+3]==="(")add(owner,v[i+2]);
      if(file==="table/mod.rs"){
        for(const [name,pattern] of entries){
          const matches=match(i,pattern)&&(name.startsWith(".")||name.includes("::")||!["fn",".","::"].includes(v[i-1])||
            (v[i-1]==="::"&&v[i-2]==="card"&&name==="paint_shipment_detail_surface"));
          if(matches&&!(name==="paint_shipment_detail_surface"&&v[i-1]==="::"))add(owner,name);
        }
      }
      if(file==="composite_workflow.rs"&&componentContractCalls.has(v[i])&&v[i+1]==="("&&!["fn",".","::"].includes(v[i-1]))add(owner,v[i]);
    }
    for(const [name] of entries){
      const expected=allTableCallContracts[file+":"+owner][name],count=counts.get(file+":"+owner+":"+name)||0;
      if(count!==expected)hits.push({line:1,rule:"missing shared table contract: "+file+":"+owner+" requires "+name+" ("+count+"/"+expected+")"});
    }
  }
  return hits;
}
function tableOwnerFingerprint(body){return createHash("sha256").update(JSON.stringify(body),"utf8").digest("hex");}
// Compact, exact token fingerprints preserve the approved body contract
// without copying production Rust into JavaScript. Call-count/CT-04-C
// diagnostics still identify semantic obligations. For legitimate changes,
// review the named owner's git diff before updating its SHA-256; no automatic
// regeneration/acceptance at runtime. JSON token boundaries are unambiguous.
const tableGeometryFingerprints=Object.freeze({
  "finish": "8f4b5054719be29e283edb67f713f2495769ee0b5324e99cad22fca55b822d88",
  "TableBody::measured": "058706047213862d159c3359dba58e5e525a256e6c867208841c3edd31d596e6",
  "TableBody::shorten": "5d9867eccaef3ace091733c94aded84f33e4b1b99841103a4afdb0c8244ec320",
  "TableScrollOutput::measured": "d96abbabffaa665729a57fa9adbc0d5e2e7650c8a36306aba9edda43d601b181",
  "TableGeometry::paint": "67d4f1dc3b4065afff2e2f80c759d2322651be30ef7ad93b6d13b3217e90f9d2",
  "paint_rail_separator": "f47720124379dfdceca9a100e696e74714893ae8d154d59ad2486801d92f00c8",
  "strict_viewport_clip": "ac5a13a1d316a85872914fef61b2ad19e912922787d0e5141ceaf381bad674d9",
  "paint_management_row_surface": "bda8150f47ffeeeddeb6b1861226021a9d9c31b49a04ddbd6de31c18d141b0ba",
  "GridEdgeCapture::finish": "1a7ea4a9fd4fd89309c040c9d6236b87ee3df013e2272d7d15d14cc403a49275",
  "paint_grid_rule": "392e7cc65c29e90768bdcf51f7ef1273e936e60ab4aba0288c6e59ae14b58f1a",
  "paint_management_row_edge": "9ad47f423058e2243a52e67148c6806c5d0d6c3c7cda37f4c2e6cd75d60b995d",
  "show": "7f80943c867aea145a6df1bfa28eb1a83c47a69119bc1941b78707243b38fac7",
  "registry_table_reserved_rows": "1b9006fa92b821b7536fcc89b9e55932bd83069224f945e235326762dc6469c5",
  "registry_table_inner": "1e349fac2333b09c200376b7b486d2b4a386cc2fa136f174236304882b4afebd",
  "ReceptionInlineRail::paint": "3f534f12f25b10ff4dcc22dd442fdfbaa075e0e8b74f0ac21874c424f78abeb9",
  "variable_rows_snapshot": "76a5d9a16be957022744a995b1520eda74b6e0af74a8dd82bf1dba834270c840",
  "row_scope": "b1f7fe938ebe5ffa5d384668205580535dc49125aedeb53589c715c018d08eea",
  "fixed_row": "677aa016fdc10d37047ede305aebb291582607f9b0162fbf9f2b73fed2980a2f",
  "selection_edge_shape": "f128ff264818c8f87e558aefb72f8e88075e0e419627954b5737351d2fd3e83e",
  "paint_table_selection_edge": "ecef27f9a987c357b5d417f6297b4529106c3d6723eeb5f71c3fc0ed89c50d03",
  "history_row": "8728334e6cb518157903326a548803b48cf47bb220d607ef450f1c345f03c177",
  "virtual_fixed_rows": "9fa5d7a0fc1cc122de8f573ea5abe3a1407dc9f6eb0d29d58449af75020ed56d",
  "management_readonly_table": "e7cdfadaac0347061e7dfd933796490d460daea9c7c33c178806edfedcfd6e43"
});
function auditTableGeometryOwners(ctx,onlyOwner=null){
  const hits=[];
  for(const [name,expected] of Object.entries(tableGeometryFingerprints)){
    if(!tableOwnerMatches(name,onlyOwner))continue;
    const body=ctx.bodies.get(name);
    if(!body||ctx.segments.get(name)!==1||tableOwnerFingerprint(body)!==expected)
      hits.push("table geometry owner changed: table/mod.rs:"+name+" (review owner diff and exact token fingerprint)");
  }
  return hits;
}
function auditLiteralDeadTableCalls(ctx,file,onlyOwner=null){
  const v=ctx.values,pairs=ctx.pairs,hits=[];
  const indices=onlyOwner===null?v.keys():ctx.indices.get(onlyOwner)??[];
  for(const i of indices){
    if(!["if","while"].includes(v[i])||!["true","false"].includes(v[i+1])||v[i+2]!=="{"||!pairs.has(i+2))continue;
    const end=pairs.get(i+2);
    let first=-1,last=-1;
    if(v[i+1]==="false"){first=i+3;last=end;}
    else if(v[i]==="if"&&v[end+1]==="else"&&v[end+2]==="{"&&pairs.has(end+2)){first=end+3;last=pairs.get(end+2);}
    if(first<0)continue;
    const name=ctx.owners[i],required=allTableCallContracts[file+":"+name]||{},body=v.slice(first,last);
    for(const entry of Object.keys(required)){
      if(contractCount(body,entry+"(")>0)hits.push("dead shared table call: "+file+":"+name+" "+entry);
    }
  }
  return hits;
}
function auditTableContractFile(file,source,context=null,onlyOwner=null){
  if(typeof source!=="string")return ["missing table contract source: "+file];
  const ctx=context??tableParse(source,file);
  if(!ctx.values.length)return ["missing table contract source: "+file];
  let i=0;
  while(ctx.values[i]==="#"&&ctx.values[i+1]==="!"&&ctx.values[i+2]==="["){
    const end=ctx.pairs.get(i+2);
    if(end===undefined)return ["unclosed table source attribute: "+file];
    if(ctx.values.slice(i+3,end).join(" ")==="cfg ( test )")return ["test-only table contract source: "+file];
    i=end+1;
  }
  const hits=auditTableCallCounts(ctx,file,onlyOwner).map(hit=>hit.rule);
  hits.push(...auditLiteralDeadTableCalls(ctx,file,onlyOwner));
  if(file==="table/mod.rs")hits.push(...auditTableGeometryOwners(ctx,onlyOwner));
  return hits;
}
function auditRequiredTableContracts(sources,contexts=new Map()){
  const hits=[];
  for(const file of requiredTableContractFiles())hits.push(...auditTableContractFile(file,sources.get(file),contexts.get(file)));
  return hits;
}
// Use actual production source in memory. Each mutation must be rejected by
// its own affected owner, not by an unrelated existing failure.
function tableOwnershipMutationSelfTest(sources){
  const table="table/mod.rs",screen="alias_manager.rs";
  const row="paint_management_row_surface(row.painter(),rect,index,selected,hovered);";
  const cell='crate::table::registry_cell(row,cells[0],field(item,"text"),Role::Text,false,(id,0));';
  const mutations=[
    [table,"outer extent","let outer_bottom=(ui.cursor().top()-ui.spacing().item_spacing.y).max(inner_rect.bottom());","let outer_bottom=inner_rect.bottom();","TableBody::measured"],
    [table,"parent viewport clip","viewport.translate(body.max_rect().min.to_vec2()).intersect(body.clip_rect())","viewport.translate(body.max_rect().min.to_vec2()).intersect(egui::Rect::EVERYTHING)","strict_viewport_clip"],
    [table,"row clip","row.restrict_shared_clip(rect);","row.restrict_shared_clip(egui::Rect::EVERYTHING);","row_scope"],
    [table,"duplicate row surface",row,row+row,"fixed_row"],
    [table,"perimeter ownership","let interior=frame.shrink(theme::FRAME_STROKE_WIDTH);","let interior=frame;","GridEdgeCapture::finish"],
    [table,"measured body bypass","let geometry=TableBody::measured(ui,native.inner_rect);","let geometry=TableBody{inner_rect:native.inner_rect,outer_bottom:native.inner_rect.bottom(),paint_bottom:None};","TableScrollOutput::measured"],
    [table,"dead row paint",row,"if false {"+row+"}","fixed_row"],
    [table,"read-only row surface","paint_management_row_surface(row.painter(),row_rect,index,false,false);","","management_readonly_table"],
    [table,"short painted frame","output.geometry.shorten(bottom)","output.geometry.shorten(layout.header_rect.bottom())","registry_table_inner"],
    [table,"native rail owner changed","paint_frame(ui,self.frame);","paint_frame(ui,Rect::ZERO);","TableGeometry::paint"],
    [table,"inline rail owner changed","paint_frame_with_painter(&painter,frame);","paint_frame_with_painter(&painter,Rect::ZERO);","ReceptionInlineRail::paint"],
    [screen,"screen cell removed",cell,"","show_page"],
    [screen,"screen cell duplicated",cell,cell+cell,"show_page"],
    [screen,"screen call dead",cell,"if false {"+cell+"}","show_page"],
    [screen,"screen comment substitute",cell,"/*"+cell+"*/","show_page"],
  ];
  for(const [file,label,before,after,owner] of mutations){
    const source=sources.get(file).replace(/\r\n/g,"\n");
    assert.equal(source.split(before).length,2,"ambiguous TUI mutation anchor "+label);
    const hits=auditTableContractFile(file,source.replace(before,after),null,owner);
    assert.ok(hits.some(hit=>hit.includes(file+":"+owner)),"TUI mutation escaped its owner: "+label);
  }
  assert.ok(auditTableContractFile("composite_workflow.rs",undefined).some(hit=>hit.includes("missing table contract source")));
  console.log("TUI_TABLE_OWNERSHIP_MUTATION_SELFTEST",JSON.stringify({rejected:mutations.length+1,files:requiredTableContractFiles().size,ownerBodies:Object.keys(tableGeometryFingerprints).length}));
}

const migratedContractFiles=Object.freeze({
  B:["order_history_manager.rs","table/mod.rs","daily_settlement_manager.rs"],
  C:["freight_manager.rs","product_manager.rs","settings_view.rs","settings_layout.rs","settings_registry.rs","settings_catalog.rs","ui_layout.rs","automatic_message_manager.rs","product_excel_ui.rs",
    "table/mod.rs","client_chooser.rs","client_manager.rs","daily_settlement_manager.rs","excel_manager.rs","order_history_manager.rs","alias_manager.rs","brand_manager.rs","model_group_manager.rs"],
  D:["manual_workspace.rs","main.rs","composite_reception.rs"]
});
const contractScopes=new Map([
  ["compile",["A","B","C"]],
  ["manual",["D"]],
  ["targeted-pending",["C"]],
  ["targeted-typography",["B"]]
]);
function requiredContractFiles(ids){
  return new Set(ids.flatMap(id=>id==="C"?[...migratedContractFiles.C,...requiredTableContractFiles()]:migratedContractFiles[id]??[]));
}
// Every source read by a selected contract must be registered in its own
// manifest even when another selected contract happens to include that file.
function migratedManifestSelfTest(){
  const required=requiredContractFiles(["C"]);
  for(const file of requiredTableContractFiles()){
    assert.ok(required.has(file),"missing CT-04-C mandatory source "+file);
  }
}
function selectedContracts(args){
  if(args.length===0)return null;
  if(args.length===1&&args[0]==="--self-test")return null;
  if(args.length===2&&args[0]==="--contracts"&&contractScopes.has(args[1]))
    return {scope:args[1],ids:contractScopes.get(args[1])};
  throw Error("Expected no arguments, --self-test, or --contracts <compile|manual|targeted-pending|targeted-typography>");
}
function auditMigratedSourceContracts(sources,ids=["B","C","D"],contexts=new Map()){
  const failures=[],executed=[],valueCache=new Map();
  const source=file=>{
    if(!sources.has(file))throw Error("Missing contract source: "+file);
    if(valueCache.has(file))return valueCache.get(file);
    if(requiredTableContractFiles().has(file)&&!contexts.has(file))contexts.set(file,tableParse(sources.get(file),file));
    const values=contexts.get(file)?.values??contractValues(sources.get(file));
    if(!values.length)throw Error("Empty production contract source: "+file);
    // A mandatory source cannot be satisfied by a test-only crate/module,
    // including leading comments, whitespace or other inner attributes.
    let i=0;
    while(values[i]==="#"&&values[i+1]==="!"&&values[i+2]==="["){
      const end=delimiterPairs(values).get(i+2);
      if(end===undefined)throw Error("Unclosed inner attribute: "+file);
      if(values.slice(i+3,end).join(" ")==="cfg ( test )")
        throw Error("Test-only source cannot satisfy "+file);
      i=end+1;
    }
    valueCache.set(file,values);
    return values;
  };
  const check=(id,label,fn)=>{
    if(!ids.includes(id))return;
    executed.push(id);
    try{fn();}catch(error){failures.push(label+": "+error.message);}
  };
  const expect=(values,pattern,count)=>{
    const found=contractCount(values,pattern);
    if(count===undefined?found===0:found!==count)
      throw Error("required "+pattern+" (found "+found+", expected "+(count??"at least 1")+")");
  };
  const required=(v,patterns)=>patterns.forEach(p=>expect(v,p));
  const forbidden=(v,patterns)=>patterns.forEach(p=>expect(v,p,0));
  check("B","CT-04-B billing roles",()=>{
    const history=source("order_history_manager.rs"),table=source("table/mod.rs"),settlement=source("daily_settlement_manager.rs");
    expect(history,"crate::table::history_amount_cell(",1);
    expect(history,'crate::table::history_amount_cell(ui,columns[4],area,&total,theme::TextState::value(row["total"].as_i64().is_some()),&warning,ui.make_persistent_id(("history-billing-caution",id)))',1);
    const amount=contractRange(table,"fn history_amount_cell(","fn history_detail_product_text(");
    expect(amount,"ManagementTableCellRole::RowTotal",1);
    required(amount,["let role=typography::ManagementTableCellRole::RowTotal;","if warning.is_empty(){history_data_text_with_state(ui,cell,total,role,true,state);","history_data_text_with_state(ui,upper,total,role,true,state);"]);
    expect(amount,"history_data_text_with_state(",2);
    const painter=contractRange(table,"fn history_data_text_with_state(","fn history_center_text(");
    required(painter,["typography::management_table_cell_color_with_state(role,state)","typography::management_table_cell_galley_with_state(ui,value,role,state)","paint_table_galley(ui,rect,x,galley,color)"]);
    expect(settlement,"ManagementTableCellRole::RowTotal",1);
    required(settlement,['report_table(section,"settlement-orders",','typography::ManagementTableCellRole::Money,typography::ManagementTableCellRole::Money,typography::ManagementTableCellRole::Money,typography::ManagementTableCellRole::RowTotal,typography::ManagementTableCellRole::Money,typography::ManagementTableCellRole::Money]','won(&order["subtotal"]),won(&order["shippingCharge"]),won(&order["vat"]),won(&order["total"]),won(&order["paidAllocated"]),won(&order["outstanding"])']);
  });
  check("C","CT-04-C pending state ownership",()=>{
    required(source("freight_manager.rs"),["crate::card::management_pending_primary_card(ui);","floating_notice::sync(","gateway.mutate_shipping("]);
    required(source("product_manager.rs"),["crate::status_notice::management_body_state_overlay(",'self.start_write("set_price"','self.start_write("upsert_brand"','self.start_write("save_alias"',"crate::card::management_pending_primary_card(ui);"]);
    const settings=source("settings_view.rs");
    const page=contractRange(settings,"pub fn show_page(","fn save_enabled("),basic=contractRange(settings,"fn show_basic(","fn show_basic_body(");
    required(page,["if !self.loaded || self.source.is_null(){crate::card::management_pending_primary_card(ui);return;}",'crate::ui_layout::management_scroll_page(ui,("settings-view",self.tab.label()),',"SettingsTab::System=>{self.show_system(scroll);false}"]);
    required(basic,['crate::ui_layout::management_scroll_page(ui,"settings-basic-body",']);
    required(settings,["!self.read_only()&&!self.busy()&&self.dirty()&&settings_required_complete(settings(&self.source),&self.draft)"]);
    for(const body of [page,basic]){
      expect(body,"crate::ui_layout::management_scroll_page(",1);
      required(body,["if clicked{self.save(gateway,ui.ctx().clone());}"]);
      forbidden(body,["self.save_bar(","management_save_page("]);
    }
    const layout=source("settings_layout.rs");
    const viewport=contractRange(source("ui_layout.rs"),"fn management_scroll_page<","fn fixed_status_slot(");
    required(viewport,["let height=ui.available_height().max(1.0);",".max_height(height).auto_shrink([false,false]).show(ui,body).inner"]);
    const footer=contractRange(layout,"fn card_save_footer(","fn card_header(");
    required(footer,["Layout::right_to_left(Align::Center)",'crate::button::action(actions,"설정 저장",theme::ButtonRole::Primary,enabled)',"crate::button::action_style(theme::ButtonRole::Primary,enabled,false).0"]);
    const registry=source("settings_registry.rs");
    required(registry,["card_header(form,role.title(),Some(count),Some((role.add_label(),editable)))","save.is_some_and(|enabled|super::settings_layout::card_save_footer(card,enabled))","VISIBLE_ROWS:usize=10","VISIBLE_ROWS,count","VISIBLE_ROWS,count,reveal,|_|table::RowTone::Alternating","let save=render_body(card);","if !editable{row.disable();}","|_|if enabled{table::RowTone::SelectedIf(false)}else{table::RowTone::Alternating}"]);
    required(layout,["PageRole::Registry=>theme::SETTINGS_REGISTRY_MAX_WIDTH","PageRole::Form=>theme::SETTINGS_FORM_MAX_WIDTH","ui.apply_shared_width(CardWidthPolicy::Bounded,width);","if self.started{self.ui.add_space(theme::SETTINGS_CARD_STACK_GAP);}","pub(super) fn card_header(form:&mut Ui,title:&str,count:Option<usize>,add:Option<(&str,bool)>)->bool"]);
    required(settings,["settings_registry::show(ui,settings_registry::Role::Account,editable,count,","settings_registry::show(ui,settings_registry::Role::Dispatch,editable,rows.len(),","settings_registry::show(ui,settings_registry::Role::Channel,editable,rows.len(),","settings_registry::show(ui,settings_registry::Role::Sender,editable,rows.len(),","settings_layout::card_header(ui,title,None,None);","self.show_work_settings(&mut stack,editable,gateway);","self.show_price_tiers(stack.next(),","self.show_sender_registry(scroll,editable)","stack.next().push_id(*key,|ui|",'settings_layout::card_header(area,"주소 데이터 관리",None,Some((action,enabled)))']);
    required(source("settings_catalog.rs"),["settings_registry::show(ui,settings_registry::Role::Catalog,editable,rows.len(),","settings_registry::detail_rows(form,settings_registry::Role::Catalog,"]);
    const reservedRegistry=contractRange(source("table/mod.rs"),"fn registry_table_reserved_rows<","fn registry_table_inner<");
    required(reservedRegistry,["let height=reserved_rows as f32*theme::MANAGEMENT_COMPACT_ROW_HEIGHT;","registry_table_inner(ui,id,labels,columns,height,true,true,count,count,reveal,tone,draw)"]);
    forbidden(reservedRegistry,["count.clamp(","count.min(","count.max("]);
    const tableSource=source("table/mod.rs");
    forbidden(tableSource,["ListContentRows","include_bottom_rail","management_table_scroll_track_rect","management_table_scroll_track_geometry","viewport.rail","layout.table_width>layout.header_content_rect.width()"]);
    required(tableSource,["let outer_bottom=(ui.cursor().top()-ui.spacing().item_spacing.y).max(inner_rect.bottom());","body.paint_bottom.unwrap_or(body.outer_bottom)","body.paint_bottom.unwrap_or(body.inner_rect.bottom())","let geometry=TableBody::measured(ui,native.inner_rect);"]);
    for(const screen of ["client_chooser.rs","client_manager.rs","daily_settlement_manager.rs","excel_manager.rs","freight_manager.rs","order_history_manager.rs","product_manager.rs"]){
      forbidden(source(screen),["management_table_scroll_track_rect(","rail:Some(scroll_track)"]);
    }
    for(const screen of ["product_manager.rs","freight_manager.rs","alias_manager.rs","brand_manager.rs","model_group_manager.rs"]){
      forbidden(source(screen),["paint_management_row_surface(","paint_management_row_edge("]);
    }
    required(tableSource,["management_table_row_body(visible,content_width);","let mut cells=column_rects(origin,widths,height,gap);","let columns=column_rects(row_rect.min,&widths,row_height,theme::SPACE_8).collect::<Vec<_>>();","restore_management_table_style(ui,spacing);","restore_management_table_style(ui,original_spacing);","ui.spacing_mut().scroll=previous.scroll;","row.restrict_shared_clip(rect);","let grid=body_column_region(rect);","management_table_column_rules(row,body_column_region(rect),&cells,gap);","management_table_column_rules(row,body_column_region(row_rect),&columns,theme::SPACE_8);","paint_rail_separator(&painter,separator,frame,header.bottom());"]);
    required(tableSource,["let edges=GridEdgeCapture::begin(ui);","let geometry=TableGeometry::new(layout,body);","edges.finish(geometry.frame,geometry.separator);","geometry.paint(ui);","let interior=frame.shrink(theme::FRAME_STROKE_WIDTH);","let rect=edge.rect.intersect(interior);","let _direct_edges=GridEdgeCapture::direct(ui);","paint_grid_rule(ui,ui.painter(),row_rule_rect(rect),theme::TableRule::Row);","edge.painter.set(edge.slot,theme::management_table_rule_shape(rect,edge.rule));","paint_management_row_edge(row,rect,None);","paint_table_selection_edge(row,rect,caps);","RowTone::in_sequence(index,count,&tone)","management_table_column_rules(row,grid,&cells,gap);","theme::TableRule::Row","theme::TableRule::Column"]);
    forbidden(tableSource,["frame_owns_bottom","RowPresentation"]);
    required(page,["settings_layout::page_width(scroll,self.tab.page_role(),|scroll|"]);
    required(basic,["settings_layout::page_width(body,SettingsTab::Basic.page_role(),|body|"]);
    required(settings,["if index+1==sections.len(){clicked=settings_layout::card_save_footer(area,self.save_enabled());}","Some(self.save_enabled())"]);
    forbidden(source("ui_layout.rs"),["fn management_save_page(","fn management_save_reserve("]);
    const messages=source("automatic_message_manager.rs");
    required(messages,["if !self.loaded{","crate::card::measured_management_section_card(ui,|card|{","crate::button::management_subtabs(body,","self.start_save(","pub fn show_confirmation("]);
    forbidden(messages,["align_management_primary_card("]);
    const menu=contractRange(source("product_excel_ui.rs"),"pub fn show_menu(","pub fn show_review(");
    required(menu,["let enabled=!self.busy()&&allowed;","menu.workbook_action(","self.start(ctx,move||export_file(native.as_ref(),client));","self.start(ctx,move||preview_file(native.as_ref(),client));"]);
    expect(menu,"let client=self.client;",2);
  });
  check("D","CT-04-D manual reception ownership",()=>{
    const manual=source("manual_workspace.rs"),intake=source("main.rs"),owner=source("composite_reception.rs");
    const render=contractRange(manual,"pub fn show(","fn manual_hover_target(");
    const activeIntake=contractRange(intake,"fn details_and_freight(","fn request_draft_confirmation(");
    expect(render,"reception_section_with_header(",3);
    for(const [ui,title] of [["source_ui","발주 원문"],["sheet","배송 정보"],["sheet","품목 및 운임"]])
      expect(render,"crate::card::reception_section_with_header("+ui+","+JSON.stringify(title)+",");
    required(render,["crate::composite_reception::reception_recipient_fields_with_search(","crate::table::inline(","crate::table::InlineHeader::ReceptionMoney{","reception_item_money_row(","reception_item_header_action(","reception_freight_money_row(","reception_item_origin_action_editable(","reception_recipient_navigator_with_feedback("]);
    for(const shared of ["crate::table::inline(","reception_item_numeric_editor(","show_selection_modal("]){
      expect(intake,shared);expect(manual,shared);
    }
    required(intake,["reception_item_money_row(","reception_freight_money_row("]);
    required(owner,[
      "reception_item_row_inner(ui,\"운임\",None,&text,active,false,remove_slot,",
      "reception_item_row_inner(ui,name,Some(quantity),&supply,active,editable,remove_slot,"
    ]);
    for(const v of [render,activeIntake]){
      expect(v,"let (responses,search_clicked,base_hovered)=crate::composite_reception::reception_recipient_fields_with_search(fields,&mut name,&mut address,&mut mobile,&mut phone,&mut note,",1);
      required(v,['"name","address","mobile","phone","note"',"if search_clicked{address_search_target=Some(("]);
      const rid=v===render?"rid":"recipient_id";
      expect(v,`if base_hovered{hovered_detail=Some(source_highlight::key(${rid},${rid},"address"));}`,1);
    }
    for(const v of [render,intake])
      required(v,["quote.item(item_id)","item_editor::product_click_intent("]);
    required(owner,["reception_recipient_fields_with_search(ui,name,address,mobile,phone,note,active,None).0",")->([Response;5],bool,bool){","[name,address,mobile,phone,note]","(responses,search_clicked,base_hovered)","base_field.contains_pointer()","active.without_field_marks(1)"]);
    required(render,["map(crate::indexed_quote)","crate::indexed_billable_freight(",'field!="product" && self.cell_editor_open()',"self.focus_editor=!blur_commit","reception_item_delete_confirmation(","selected_cell_editor_on_rect("]);
    required(intake,["map(indexed_quote)","indexed_billable_freight("]);
    required(manual,["ItemEditor::new(","crate::input::reception_numeric_edit_finished(","add_selected_manual_product(service.as_ref()","ReadOperation::CalculateReceptionQuote"]);
    forbidden(render,["reception_items_header_with_amount_label(","reception_item_row_editable(",'"step_manual_quantity"',"interaction.double_clicked()","manual_linked_table_cell(","manual_table_heading(",'egui::Grid::new(("manual-products"']);
    forbidden(manual,["ProductSearch::new("]);
    const navigator=contractRange(render,"let mut next_recipient=None;","},|fields|{");
    const setup=contractRange(navigator.concat(contractValues("END")),"let navigation_feedback=","|header|{");
    required(setup,["(!self.direct_input).then_some(shipment_navigation_highlight);"]);
    const header=contractRange(navigator.concat(contractValues("END")),"|header|{","END");
    required(header,["reception_recipient_navigator_with_feedback(","navigation_feedback","rows.len(),can_switch"]);
    forbidden(header,["self.direct_input"]);forbidden(navigator,["add_enabled_ui("]);
  });
  if(ids.includes("C")){
    for(const file of requiredTableContractFiles()){
      if(sources.has(file)&&!contexts.has(file))contexts.set(file,tableParse(sources.get(file),file));
    }
    const tableFailures=auditRequiredTableContracts(sources,contexts);
    failures.push(...tableFailures);
    if(tableFailures.length===0){
      try{tableOwnershipMutationSelfTest(sources);}
      catch(error){failures.push("TUI table mutation self-test: "+error.message);}
    }
  }
  if(executed.length!==ids.length||ids.some(id=>!executed.includes(id)))
    throw Error("Incomplete migrated source contract selection");
  return {failures,executed};
}

// Only read the fixed source set; A keeps the full production traversal.
// The regular full audit uses the same helpers without a second scan.
function auditSelectedContracts(root,selection){
  const {scope,ids}=selection;
  const src=resolve(root,"egui-app/src");
  const sources=new Map(),executed=[];
  const failures=[];
  const required=requiredContractFiles(ids);
  const paths=ids.includes("A")?walkRustFiles(src):[...required].map(file=>resolve(src,file));
  let productionCount=0;
  for(const path of paths){
    const file=relative(src,path).replaceAll("\\","/");
    const source=readFileSync(path,"utf8").replace(/\r\n/g,"\n");
    if(source.startsWith("#![cfg(test)]")){
      if(required.has(file))throw Error("Test-only source cannot satisfy "+file);
      continue;
    }
    productionCount++;
    if(required.has(file))sources.set(file,source);
    if(ids.includes("A"))
      for(const hit of auditDividerContracts(productionTokens(source),file))
        failures.push("CT-04-A "+file+":"+hit.line+" "+hit.rule);
  }
  if(ids.includes("A")){
    if(!productionCount)throw Error("No production source available for CT-04-A");
    executed.push("A");
  }
  for(const file of required)if(!sources.has(file))throw Error("Missing production contract source: "+file);
  const result=auditMigratedSourceContracts(sources,ids.filter(id=>id!=="A"));
  executed.push(...result.executed);failures.push(...result.failures);
  if(!ids.length||executed.length!==ids.length||ids.some(id=>!executed.includes(id)))
    throw Error("Incomplete contract scope: "+scope);
  for(const rule of failures)console.error(rule);
  console.log("EGUI_SOURCE_CONTRACT_AUDIT",JSON.stringify({scope,selected:ids,executed,files:productionCount,failures:failures.length}));
  if(failures.length)process.exitCode=1;
}
// Registry input cells are fixed by their table owner, not native response
// measurement. Require the actual call chain in production source, in
// addition to the mandatory rendered account-screen geometry test.
const registryInputContractFiles=["settings_layout.rs","client_manager.rs","settings_view.rs","account_fields.rs","table/mod.rs","input/mod.rs","dropdown/mod.rs","ui_tokens.rs","typography.rs","product_manager.rs","freight_manager.rs","highlight/native.rs","highlight/mod.rs","automatic_message_manager.rs","main.rs","manual_workspace.rs","composite_reception.rs"];
function auditRegistryInputContracts(sources,onlyFile=null){
  const failures=[],parsed=new Map();
  const check=(file,fn,patterns)=>{
    if(onlyFile!==null&&file!==onlyFile)return;
    try{
      if(!sources.has(file))throw Error("missing production source");
      if(!parsed.has(file)){
        const v=contractValues(sources.get(file));
        parsed.set(file,{v,scopes:functionScopes(v,delimiterPairs(v))});
      }
      const {v,scopes}=parsed.get(file);
      const body=fn===null?v:v.filter((_,i)=>scopes[i]===fn);
      if(!body.length)throw Error("missing production owner "+fn);
      for(const [pattern,count] of patterns){
        const actual=contractCount(body,pattern);
        if(actual!==count)throw Error("expected "+count+" of "+pattern+", found "+actual);
      }
    }catch(error){failures.push("registry input contract "+file+":"+(fn??"root")+": "+error.message);}
  };
  check("settings_view.rs","show_account_rows",[
    ['for (column,key) in ["bank","number","holder"].into_iter().enumerate()',1],
    ["account_fields::edit_registry_cell(row,&cells,column,(&id,key),&mut highlights,key,&bank,&mut current,stored_number,editable)",1],
    ["highlights.paint_registry_inputs(ui.ctx(),account_viewport);",1],["highlight::field_outline(",0]
  ]);
  check("account_fields.rs","edit_registry_cell",[
    ["crate::table::registry_edit_cell(ui,cells,column,id,highlights,|editor,width,margin|",1],
    ["edit(editor,key,bank,current,width,Some(margin),stored_number)",1],
    ["crate::ui_primitives::paint_required_star(editor,",1],["margin.left=",0],["rect.left()+f32::from(margin.left)",1]
  ]);
  check("account_fields.rs","edit",[
    ["crate::dropdown::management_input_suggestions(ui,current,width,registry_margin,suggestions)",1],
    ["crate::input::registry_text_field(ui,current,width,margin)",1],["highlight::field_outline(",0]
  ]);
  check("table/mod.rs","registry_grid_column",[
    ["let left=if index==0{cell.left()}else{(cells[index-1].right()+cell.left())*0.5};",1],
    ["let right=if index+1==cells.len(){cell.right()}else{(cell.right()+cells[index+1].left())*0.5};",1],
    ["Rect::from_min_max(egui::pos2(left,cell.top()),egui::pos2(right,cell.bottom()))",1]
  ]);
  check("table/mod.rs","registry_edit_cell",[
    ["let column=registry_grid_column(cells,index);",1],
    ["let rect=crate::ui_layout::geometry::aligned_rect(column);",1],
    [".shrink(",0],[".shrink2(",0],
    ["if response.enabled()&&clip.is_positive(){highlights.cells.push((ui.painter().with_shared_clip(clip),rect,response.id,response.hovered()));}",1],
    ["response.clone()",0],
    ["let clip=ui.clip_rect().intersect(rect);",1],
    ["typography::registry_input_text_margin((cell.left()-column.left()).round() as i8,(column.right()-cell.right()).round() as i8)",1],
    ["control_cell(ui,id,rect,clip,egui::Layout::left_to_right(Align::Center),enabled,true,|editor|draw(editor,rect.width(),margin))",1]
  ]);
  check("ui_tokens.rs",null,[["REGISTRY_EDITOR_FOCUS_INSET",0]]);
  check("table/mod.rs","paint_registry_inputs",[
    ["crate::highlight::paint_outline(&painter,rect,crate::highlight::Geometry::TableRow,role);",1],
    ["let focused=if ctx.input(|input|input.focused){ctx.memory(|memory|memory.focused())}else{None};",1],
    ["focused:focused==Some(id),hovered,..Default::default()",1],
    ["let clip=rect.intersect(painter.clip_rect()).intersect(viewport);",1],
    ["if !clip.is_positive(){continue;}",1],
    ["let painter=painter.with_shared_clip(clip);",1],
    ["let hovered=hovered&&pointer.is_some_and(|pos|clip.contains(pos));",1]
  ]);
  check("typography.rs","registry_input_text_margin",[
    ["input_text_margin(crate::ui_tokens::SPACE_8 as i8,0)",1],
    ["margin.left+=leading;",1],["margin.right+=trailing;",1],["margin.left=",0],["margin.right=",0]
  ]);
  check("dropdown/mod.rs","management_input_suggestions",[
    ["crate::input::suggestion_text_field(ui,current,width,registry_margin,editor_id,ime_guard)",1]
  ]);
  check("input/mod.rs","registry_text_field",[
    ["let height=ui.max_rect().height();",1],
    ["singleline_editor(value,egui::TextStyle::Body,width,Align::LEFT,margin).frame(false).layouter(&mut layouter)",1],["let mut layouter=typography::registry_input_galley;",1],
    ["allocate_singleline_field(ui,Vec2::new(width,height),edit,None)",1],
    [".frame(true)",0],["highlight::field_outline(",0]
  ]);
  check("input/mod.rs","suggestion_text_field",[
    ['suggestion_text_field_inner(ui,value,width,registry_margin,id,ime_guard,"",false)',1]
  ]);
  check("input/mod.rs","suggestion_text_field_with_hint",[
    ["suggestion_text_field_inner(ui,value,width,None,id,ime_guard,hint,required)",1]
  ]);
  check("input/mod.rs","suggestion_text_field_inner",[
    ["let inline=registry_margin.is_some();",1],
    ["let height=if inline{ui.max_rect().height()}else{theme::INPUT_HEIGHT};",1],
    ["let width=if inline{width}else{form_field_width(ui,width)};",1],
    ["let margin=registry_margin.unwrap_or_else(||typography::form_input_margin_for_font(ui,",1],
    ["singleline_editor(value,typography::input_control_font(),width,Align::LEFT,margin).frame(!inline).id(id)",1],["let mut layouter=typography::registry_input_galley;",1],["if inline{edit=edit.layouter(&mut layouter);}",1],
    ["if inline{allocate_singleline_field(ui,size,edit,None)}",1], ["else{allocate_singleline_field_with_required(ui,size,edit,required)}",1],
    [".frame(true)",0],["highlight::field_outline(",0]
  ]);
  // Same money-cell owner in both actual screens; preserve the approved
  // product suffix anchor and the native input's own focus/navigation.
  check("product_manager.rs","show_catalog_surface",[
    ['crate::table::worksheet_money_cell(row,("product-price-edit",key.as_str()),cells[offset+2],row_clip,',1],
    ["crate::table::worksheet_money_field(inputs,&mut entry.input)",1]
  ]);
  check("freight_manager.rs","rate_worksheet",[
    ['let row_clip=row.clip_rect();crate::table::worksheet_money_cell(row,("freight-rate-edit",id),cells[1],row_clip,enabled,|input|{',1],
    ["crate::table::registry_actions(",0],
    ['navigation.before(input.ctx(),id,amount);let response=crate::input::money_field_with_unit(input,amount,true,"",theme::SPACE_8,typography::DataValueContext::Table);navigation.record(id,response,amount);',1]
  ]);
  check("table/mod.rs","worksheet_money_cell",[
    ["let (rect,clip)=money_editor_rects(cell,row_clip);",1],
    ["control_cell(ui,id,rect,clip,egui::Layout::left_to_right(Align::Center),enabled,true,draw)",1]
  ]);
  check("table/mod.rs","money_editor_rects",[
    ["let width=(cell.width()-2.0*WORKSHEET_MONEY_EDITOR_INSET).min(theme::WORKSHEET_MONEY_EDITOR_WIDTH).max(1.0);",1],
    ["let rect=crate::ui_layout::geometry::aligned_rect(Rect::from_center_size(cell.center(),Vec2::new(width,theme::INPUT_HEIGHT)));",1],
    ["(rect,cell.intersect(scroll_clip))",1]
  ]);
  check("table/mod.rs","worksheet_money_field",[
    ['crate::input::money_field_with_unit(ui,value,true,"원",WORKSHEET_MONEY_TRAILING_INSET-WORKSHEET_MONEY_EDITOR_INSET,typography::DataValueContext::Table)',1]
  ]);
  check("input/mod.rs","allocate_singleline_field",[
    ["let place=|slot:&mut Ui|crate::highlight_native::fixed_text_edit_geometry(slot,|slot|slot.shared_add_sized(size,edit));",1]
  ]);
  check("input/mod.rs","multiline_text_field",[
    ["crate::highlight_native::fixed_text_edit_geometry(ui,|ui|ui.add_enabled(enabled,editor))",1]
  ]);
  check("input/mod.rs","multiline_text_field_sized_with_hint",[
    ["let response=if frame{crate::highlight_native::fixed_text_edit_geometry(ui,|ui|ui.shared_add_sized(size,editor))}else{ui.shared_add_sized(size,editor)};",1]
  ]);
  check("highlight/native.rs","fixed_text_edit_geometry",[
    ["let previous=ui.style().visuals.widgets.active.expansion;",1],
    ["ui.style_mut().visuals.widgets.active.expansion=0.0;",1],
    ["let result=draw(ui);ui.style_mut().visuals.widgets.active.expansion=previous;result",1]
  ]);
  // HL-X04~07: required owner scopes, not merely file-wide presence.
  check("automatic_message_manager.rs","message_editor_surface",[
    ["crate::input::template_editor_surface(ui,width,",1],
    ["highlight::paint_outline(",0],["template_editor_frame(",0]
  ]);
  for(const fn of ["edit_plain_message","edit_template_blocks"]){
    check("automatic_message_manager.rs",fn,[["message_editor_surface(",1]]);
  }
  check("input/mod.rs","template_editor_surface",[
    ["crate::highlight::prioritized_stroke(",1],["crate::highlight::paint_parts(",1],
    ["Stroke::new(theme::FRAME_STROKE_WIDTH,egui::Color32::TRANSPARENT)",1],
    ["highlight::paint_outline(",0]
  ]);
  check("input/mod.rs","flexible_text_field",[
    ["flexible_text_field_with_required(ui,value,width,placeholder,false)",1]
  ]);
  check("input/mod.rs","flexible_text_field_with_required",[
    ["allocate_singleline_field_with_required(ui,size,edit,required)",1],
    ["highlight::field_outline(",0]
  ]);
  check("input/mod.rs","allocate_singleline_field_with_required",[
    ["allocate_singleline_field(ui,size,edit.frame(false),None)",1],
    ["ui.painter().set(background,crate::highlight::form_input_frame(response.rect,fill,rest,required,response.has_focus()))",1],
    ["highlight::field_outline(",0]
  ]);
  check("highlight/mod.rs","form_input_frame",[
    ["if required{Some(theme::required_input_palette().border)}",1],
    ["if focused{Some(theme::border_ink(theme::BorderRole::Focus))}",1],
    ["Stroke::new(theme::INPUT_HIGHLIGHT_STROKE_WIDTH,ink)",1],
    ["Geometry::Control.corners()",1],["egui::StrokeKind::Inside",1]
  ]);
  check("input/mod.rs","fixed_hyphen_field",[
    ['flexible_text_field_with_required(ui,value,width,"",required)',1]
  ]);
  check("settings_view.rs","edit_identity",[
    ["settings_layout::form_text_controls(ui,label,FieldRow::Editor,role,&mut value,required)",1],
    ["crate::input::flexible_text_field_with_required(",0],["crate::input::fixed_hyphen_field(",0]
  ]);
  check("settings_view.rs","edit_input_width",[
    ["settings_layout::form_text_controls(ui,label,row_role,role,&mut current,false)",1],
    ["crate::input::phone_field(",0],["crate::input::flexible_text_field(",0]
  ]);
  check("settings_layout.rs","form_text_controls",[
    ["row.render(ui,label,60.0,",1],["let width=preferred.min(line.available_width());",1],
    ["FormTextRole::Date=>crate::input::fixed_hyphen_field(line,value,width,crate::input::FixedHyphenPattern::CalendarDate,required)",1],
    ["FormTextRole::ContactText=>theme::RECIPIENT_MOBILE_INPUT_WIDTH",1],
    ['crate::input::flexible_text_field_with_required(line,value,width,"",required)',1]
  ]);
  check("settings_layout.rs","directory_field_width",[["ui.available_width().min(theme::SETTINGS_ACCOUNT_PICKER_MAX_WIDTH)",1]]);
  check("settings_layout.rs","form_selection_controls",[
    ["row.render(ui,label,60.0,",1],
    ["FormSelectionRole::Directory=>directory_field_width(line)",1],
    ["crate::dropdown::management_dropdown(line,caption,width,true,",1],
    ["crate::dropdown::management_dropdown_option(menu,selected,id,&label).clicked()",1]
  ]);
  check("settings_view.rs","directory_picker",[
    ["settings_layout::form_selection_controls(ui,label,row_role,FormSelectionRole::Directory,caption,&mut selected,choices)",1],
    ["crate::dropdown::management_dropdown(",0]
  ]);
  check("client_manager.rs","editor_fields_in_grid",[
    ['draft["businessAccountIds"]',0],['"business-account"',0]
  ]);
  check("client_manager.rs","editor_fields_in_grid",[
    ['Self::compact_contact_and_address(ui,draft,&mut self.address_parts,show_required,"client-registration-contact",',1],
    ["crate::input::phone_field(",0]
  ]);
  check("client_manager.rs","compact_contact_and_address",[
    ["show_required.then_some(!client_contact_complete(sender))",1],
    ["crate::composite_reception::delivery_contact_row(body,row_id,name,contact_required,|line,index,width|",1],
    ['let key=match index{0=>"name",2=>"mobile",_=>"phone"};',1],
    ["if compact_name{width.min(theme::SETTINGS_CLIENT_NAME_FIELD_WIDTH)}else{width}",1],
    ["crate::input::compact_text_field(line,&mut value,width,true)",1],
    ["else{crate::input::phone_field(line,&mut value,width,None)};",1],
    ["if response.changed(){sender[key]=Value::String(value);}",1]
  ]);
  check("client_manager.rs","editor_fields_in_grid",[
    ['settings_layout::form_selection_controls(ui,"주 사용 입금계좌",',1]
  ]);
  for(const fn of ["client_tier_edit","client_payment_edit","client_vat_default_edit"]){
    check("client_manager.rs",fn,[["settings_layout::form_selection_controls(",1],["crate::dropdown::management_dropdown(",0]]);
  }
  check("settings_view.rs","show_sender_registry",[
    ["self.sender_registry_view_rows()",1],["self.sender_registry_rows(",1],["Some(self.save_enabled())",1]
  ]);
  check("settings_view.rs","show_channel_modal",[
    ['crate::floating_notice::clicked(ctx,"settings.channel.apply",&action)',1],
    ['crate::floating_notice::publish(ctx,"settings.channel.apply",crate::floating_notice::Tone::Validation,error)',1],
    ['crate::floating_notice::clear_source(ctx,"settings.channel.apply")',5],
    ["modal.error=Some(error)",0],
    [".navigation_tabs(&tabs,None)",1],
    ["interview_dropdown(ui,",1],["show_intake_kind(ui,modal)",1],["show_intake_sources(ui,modal,&kind)",1],
    ["show_interview_price(ui,",1],["show_interview_account(ui,",1],
    ["channel_location_controls(ui,&mut modal.row,&locations,&mut modal.locations_committed,&mut modal.default_location_answered,editing)",1],["show_interview_customer_name(ui,",1],["show_interview_route_name(ui,",1],
    ["settings_vat::interview_input(",2],["settings_vat::interview_charge(",2],["show_channel_default_location(",1],["show_channel_free_parcel_minimum(",1],['settings_vat::interview_preview(ui,&modal.row["policy"],&mut modal.vat_example,parcel_price)',1],
    ["settings_layout::form_selection_controls(",0],["crate::dropdown::management_dropdown(",0],
    ["settings_layout::form_binary_switch(",0],["settings_vat::controls(",0],
    ['directory_picker(ui,&mut modal.row,"businessId",',0],["dispatch_default_sender_controls(",0]
  ]);
  check("settings_view.rs","interview_dropdown",[
    ["settings_layout::selection_sentence(",1],
    ["crate::dropdown::management_dropdown(",1],
    ["crate::dropdown::management_dropdown_option(",1]
  ]);
  check("settings_view.rs","channel_location_controls",[
    ["settings_layout::channel_location_columns(",1],
    ["crate::table::registry_table_framed_rows(",1],
    ["crate::checkbox::management_table_checkbox(",1],
    ["management_table_radio(",0]
  ]);
  check("settings_view.rs","address_search_field_with_required",[["settings_layout::address_search_controls(ui,label,FieldRow::Editor,&mut address,required)",1],["crate::input::flexible_text_field_with_required(",0],["crate::button::action_with_min_width(",0]]);
  check("settings_view.rs","postcode_search_field",[["settings_layout::postcode_search_controls(ui,row_role,&mut code)",1],["crate::input::flexible_text_field(",0],["crate::button::action_with_min_width(",0]]);
  check("settings_view.rs","show_business_modal",[
    ["settings_layout::business_lookup_controls(ui,&mut number,!modal.number_locked,modal.needs_attention(\"registrationNo\"))",1],
    ['directory_picker(ui,&mut modal.row,"senderId",',0],
    ['directory_picker(ui,&mut modal.row,"accountId",',0]
  ]);
  check("settings_view.rs","show_work_settings",[
    ['directory_picker(content,&mut self.draft,"defaultBusinessId",',0],
    ['edit_input_width(content,&mut self.draft,"operatorName",',1]
  ]);
  check("settings_layout.rs","input_action_controls",[["let button_width=action.button_width(ui);",1],["let input_width=if stacked{available}else{available-button_width-theme::SPACE_8};",1],["let field=input(slot,preferred_input.min(input_width.max(1.0)));",1],["crate::button::action_with_min_width(slot,action.caption(),theme::ButtonRole::Standard,action.enabled(),button_width)",1]]);
  check("settings_layout.rs","address_search_controls",[["input_action_controls(ui,label,row,f32::INFINITY,InputAction::AddressSearch,|slot,width|crate::input::flexible_text_field_with_required(slot,value,width,\"\",required))",1]]);
  check("settings_layout.rs","postcode_search_controls",[["input_action_controls(ui,\"우편번호\",row,theme::SETTINGS_SENDER_POSTCODE_WIDTH,InputAction::AddressSearch,|slot,width|crate::input::flexible_text_field(slot,value,width,\"\"))",1]]);
  check("settings_layout.rs","business_lookup_controls",[["line.add_enabled_ui(editable,|line|crate::input::fixed_hyphen_field(line,number,width,crate::input::FixedHyphenPattern::BusinessNumber,required)).inner",1]]);
  check("input/mod.rs","reception_text_editor_at_click",[
    ["crate::highlight_native::fixed_text_edit_geometry(&mut placed,|placed|edit.show(placed))",1],
    ["edit.show(&mut placed)",0],["edit.show(",1]
  ]);
  for(const fn of ["reception_recipient_inline_cell_editor","reception_inline_cell_editor","reception_money_editor_at_rect","reception_quantity_editor"]){
    check("input/mod.rs",fn,[["reception_text_editor_at_click(",1]]);
  }
  check("highlight/mod.rs","recipient_editor_owns",[
    ["self.editing[index]",1],["self.required[index]",0]
  ]);
  check("highlight/mod.rs","recipient_read_role",[
    ["if self.recipient_editor_owns(index){return None;}",1],
    ["self.states(index,review).resolve()",1]
  ]);
  check("input/mod.rs","reception_recipient_inline_cell_editor",[
    ["ui.with_restricted_shared_clip(visible.intersect(cell),|ui|{",1],
    ["ui.use_owner_pane_clip(",0],
    ["ui.set_clip_rect(",0],
    ["let role=states.resolve();",1],
    ["if let Some(role)=role{crate::highlight::field_background(ui,cell,role,true);}",1],
    ["edit.frame(false).text_color(ink)",1],
    ["if let Some(role)=role{crate::highlight::field_outline(ui,cell,role);}",1]
  ]);
  check("composite_reception.rs","recipient_read_field",[
    ["active.recipient_read_role(index,crate::one_touch::recipient(ui,index))",1],
    ["active.recipient_editor_owns(index)",1]
  ]);
  check("client_manager.rs","compact_contact_and_address",[
    ["crate::popup::active_form_label_width(ui).unwrap_or_else(",1],
    ["delivery_contact_row(",1],["worksheet_labeled_grid_row(",2],
    ["show_required.then_some(!client_contact_complete(sender))",1]
  ]);
  check("client_manager.rs","editor_fields_in_grid",[
    ["Self::compact_contact_and_address(",1],["self.search_tag_editor(",1],["client_contact_fields(",0]
  ]);
  check("client_manager.rs","search_tag_editor",[
    ['modal_grid_row(ui,"검색 태그",',1]
  ]);
  check("ui_layout.rs","tag_block_editor",[
    ["fixed_result_viewport(",1],
    ["TagBlockLayout::Compact=>{let entry=draw_entry(ui);",1],
    ["theme::role_surface_frame(theme::SurfaceRole::Input,theme::VisualState::Normal,theme::CONTROL_RADIUS)",1]
  ]);
  check("composite_reception.rs","delivery_contact_row",[
    ["worksheet_inline_labeled_control(",2],["worksheet_labeled_grid_row(",1],
    ['contact_label("휴대폰")',1],['contact_label("전화")',1]
  ]);
  check("composite_reception.rs","reception_recipient_fields_with_search",[
    ["recipient_read_field(",3],["crate::input::reception_party_text_field(line,&mut base,width,false,false)",1],["delivery_contact_row(",1],["worksheet_contact_labeled_grid(ui,label_width,",1],
    ["active.role(",0],["active.editor_owns(",0]
  ]);
  check("main.rs","details_and_freight",[
    ["recipient_highlights.states(field_index,crate::one_touch::recipient(contents,field_index))",1],
    ['(if field=="address"{recipient_highlights.without_field_marks(1)}else{recipient_highlights}).states(field_index,crate::one_touch::recipient(fields,field_index))',1],
    ["crate::input::reception_recipient_inline_cell_editor(",2],
    ["reception_recipient_inline_cell_editor(contents,response.rect,response.interact_rect,",1],
    ["reception_recipient_inline_cell_editor(fields,response.rect,response.interact_rect,",1],
    ["crate::input::reception_item_numeric_editor(",2],
    ["crate::input::reception_freight_inline_cell_editor_emphasized(",2]
  ]);
  check("manual_workspace.rs","show",[
    ["recipient_highlights.states(field_index,crate::one_touch::recipient(fields,field_index))",1],
    ["recipient_highlights,Some((crate::delivery_information::split(row),cfg!(windows)",1],
    ["selected_cell_editor_on_rect(fields,response.rect,response.interact_rect,",1],
    ["manual_assignment_drop_hit(fields,response.interact_rect,drag_pointer)",1],
    ["paint_manual_assignment_recommendation(fields,response.interact_rect,hovered)",1]
  ]);
  check("manual_workspace.rs","selected_cell_editor_on_rect",[
    ["crate::input::reception_recipient_inline_cell_editor(",1],
    ["reception_recipient_inline_cell_editor(ui,rect,visible,",1],
    ["!visible.contains(pos)",1],
    ["crate::input::reception_item_numeric_editor(",1],
    ["crate::input::reception_freight_inline_cell_editor(",1],
    ["crate::input::reception_inline_cell_editor(",1]
  ]);
  check("input/mod.rs","reception_recipient_read_field",[["edit.frame(false)",2],["edit.interactive(false)",1]]);
  check("composite_reception.rs","reception_recipient_emphasis",[["reception_recipient_read_field(ui,value,width,phone,role,editor_owns)",1]]);
  return failures;
}
// Negative controls use actual production text and reanalyze only the mutated file.
function registryInputMutationSelfTest(sources){
  const adapter="crate::highlight_native::fixed_text_edit_geometry(\n        &mut placed,|placed|edit.show(placed))";
  const mutations=[
    ["form text width override","settings_layout.rs","form_text_controls","let width=preferred.min(line.available_width());","let width=preferred;"],
    ["form date widget bypass","settings_layout.rs","form_text_controls","FormTextRole::Date=>crate::input::fixed_hyphen_field(line,value,width,crate::input::FixedHyphenPattern::CalendarDate,required)","FormTextRole::Date=>crate::input::flexible_text_field(line,value,width,\"\")"],
    ["form directory width override","settings_layout.rs","form_selection_controls","FormSelectionRole::Directory=>directory_field_width(line)","FormSelectionRole::Directory=>line.available_width()"],
    ["form identity required lost","settings_view.rs","edit_identity","settings_layout::form_text_controls(ui,label,FieldRow::Editor,role,&mut value,required)","settings_layout::form_text_controls(ui,label,FieldRow::Editor,role,&mut value,false)"],
    ["client form shared row bypass","client_manager.rs","compact_contact_and_address","crate::composite_reception::delivery_contact_row(body,row_id,name,contact_required,|line,index,width|","crate::composite_reception::delivery_contact_row(body,row_id,name,None,|line,index,width|"],
    ["client phone editor bypass","client_manager.rs","compact_contact_and_address","else{crate::input::phone_field(line,&mut value,width,None)};","else{crate::input::compact_text_field(line,&mut value,width,true)};"],
    ["client input role reversed","client_manager.rs","compact_contact_and_address",'let key=match index{0=>"name",2=>"mobile",_=>"phone"};','let key=match index{0=>"name",2=>"phone",_=>"mobile"};'],
    ["client changed result discarded","client_manager.rs","compact_contact_and_address","if response.changed(){sender[key]=Value::String(value);}","if response.changed()&&false{sender[key]=Value::String(value);}"],
    ["shared width budget bypass","settings_layout.rs","input_action_controls","preferred_input.min(input_width.max(1.0))","preferred_input"],
    ["address required state lost","settings_layout.rs","address_search_controls","slot,value,width,\"\",required","slot,value,width,\"\",false"],
    ["postcode width overridden","settings_layout.rs","postcode_search_controls","InputAction::AddressSearch,|slot,width|crate::input::flexible_text_field(slot,value,width,\"\")","InputAction::AddressSearch,|slot,width|crate::input::flexible_text_field(slot,value,500.0,\"\")"],
    ["business lock ignored","settings_layout.rs","business_lookup_controls","line.add_enabled_ui(editable,|line|","line.add_enabled_ui(true,|line|"],
    ["recipient parent clip bypass","input/mod.rs","reception_recipient_inline_cell_editor",
      "ui.with_restricted_shared_clip(visible.intersect(cell),|ui|{","ui.with_restricted_shared_clip(cell,|ui|{"],
    ["recipient read clip dropped","main.rs","details_and_freight",
      "contents,response.rect,response.interact_rect,&mut editor.cell.text","contents,response.rect,response.rect,&mut editor.cell.text"],
    ["hidden recipient drop","manual_workspace.rs","show",
      "manual_assignment_drop_hit(fields,response.interact_rect,drag_pointer)","manual_assignment_drop_hit(fields,response.rect,drag_pointer)"],
    ["hidden recipient drop paint","manual_workspace.rs","show",
      "paint_manual_assignment_recommendation(fields,response.interact_rect,hovered)","paint_manual_assignment_recommendation(fields,response.rect,hovered)"],
    ["registry inset restored","table/mod.rs","registry_edit_cell",
      "let rect=crate::ui_layout::geometry::aligned_rect(column);","let rect=crate::ui_layout::geometry::aligned_rect(column.shrink(3.0));"],
    ["registry final viewport bypass","table/mod.rs","paint_registry_inputs",
      "let clip=rect.intersect(painter.clip_rect()).intersect(viewport);",
      "let clip=rect.intersect(painter.clip_rect());"],
    ["registry hidden hover bypass","table/mod.rs","paint_registry_inputs",
      "let hovered=hovered&&pointer.is_some_and(|pos|clip.contains(pos));",
      "let hovered=hovered;"],
    ["registry rounded outline","table/mod.rs","paint_registry_inputs",
      "crate::highlight::paint_outline(&painter,rect,crate::highlight::Geometry::TableRow,role);",
      "crate::highlight::paint_outline(&painter,rect,crate::highlight::Geometry::Control,role);"],
    ["registry native frame","input/mod.rs","registry_text_field",
      "margin).frame(false).layouter(&mut layouter);\n    allocate_singleline_field(ui,Vec2::new(width,height),edit,None)",
      "margin).frame(true).layouter(&mut layouter);\n    allocate_singleline_field(ui,Vec2::new(width,height),edit,None)"],
    ["registry suggestion frame","input/mod.rs","suggestion_text_field_inner",
      "margin).frame(!inline).id(id)","margin).frame(true).id(id)"],
    ["registry margin overwritten","typography.rs","registry_input_text_margin",
      "margin.right+=trailing;","margin.right+=trailing; margin.left=5;"],
    ["registry deferred paint missing","settings_view.rs","show_account_rows",
      "highlights.paint_registry_inputs(ui.ctx(),account_viewport);","drop(highlights);"],
    ["message double outline","automatic_message_manager.rs","message_editor_surface",
      "let editor=crate::input::template_editor_surface(ui,width,|surface|{",
      "let editor=crate::input::template_editor_surface(ui,width,|surface|{crate::highlight::paint_outline(ui.painter(),rect,geometry,role);"],
    ["required native frame","input/mod.rs","allocate_singleline_field_with_required",
      "allocate_singleline_field(ui,size,edit.frame(false),None)","allocate_singleline_field(ui,size,edit,None)"],
    ["direct adapter bypass","input/mod.rs","reception_text_editor_at_click",adapter,"edit.show(&mut placed)"],
    ["required role dropped","highlight/mod.rs","form_input_frame",
      "if required{Some(theme::required_input_palette().border)}","if false{Some(theme::required_input_palette().border)}"],
    ["missing source","automatic_message_manager.rs","message_editor_surface",null,null],
    ["comment substitute","input/mod.rs","reception_text_editor_at_click",adapter,"/*"+adapter+"*/edit.show(&mut placed)"],
    ["test substitute","input/mod.rs","reception_text_editor_at_click",adapter,"edit.show(&mut placed)"],
    ["wrong owner substitute","input/mod.rs","reception_text_editor_at_click",adapter,"edit.show(&mut placed)"],
    ["read owner retained","highlight/mod.rs","recipient_editor_owns",
      "fn recipient_editor_owns(self,index:usize)->bool{self.editing[index]}",
      "fn recipient_editor_owns(self,index:usize)->bool{self.required[index]&&self.editing[index]}"],
  ];
  for(const [label,file,owner,before,after] of mutations){
    const copy=new Map(sources);
    const original=copy.get(file);
    assert.equal(typeof original,"string","missing self-test baseline "+file);
    if(before===null){copy.delete(file);}
    else{
      const normalized=original.replace(/\r\n/g,"\n");
      assert.equal(normalized.split(before).length,2,"ambiguous self-test anchor "+label);
      let changed=normalized.replace(before,after);
      if(label==="test substitute")changed+="\n#[cfg(test)] mod hl_false_owner { fn reception_text_editor_at_click(){"+adapter+";} }";
      if(label==="wrong owner substitute")changed+="\nfn hl_wrong_owner(){"+adapter+";}";
      copy.set(file,changed);
    }
    const hits=auditRegistryInputContracts(copy,file);
    assert.ok(hits.some(hit=>hit.startsWith("registry input contract "+file+":"+owner+":")),"mutation escaped its owner: "+label);
  }
  console.log("HL_REGISTRY_MUTATION_SELFTEST",JSON.stringify({rejected:mutations.length}));
}
function walkRustFiles(p){
  return readdirSync(p,{withFileTypes:true}).flatMap(e=>
    e.isDirectory()?walkRustFiles(resolve(p,e.name)):e.name.endsWith(".rs")?[resolve(p,e.name)]:[]);
}
// Address UI: owner scopes and final consumer arguments are jointly locked.
const addressDetailOwners=[
  [
    "ui_layout.rs",
    "search_result_viewport",
    "{ fixed_result_viewport ( ui , \"address-results\" , height , | list | { list . spacing_mut ( ) . item_spacing . y = 0.0 ; let mut skipped = 0.0 ; for ( index , ( count , similar , force ) ) in rows . enumerate ( ) { let row_height = search_result_height ( count , similar ) ; let top = list . cursor ( ) . top ( ) + skipped ; if ! force && ( top + row_height < list . clip_rect ( ) . top ( ) || top > list . clip_rect ( ) . bottom ( ) ) { skipped + = row_height ; continue ; } if skipped > 0.0 { list . shared_allocate_space ( Vec2 :: new ( 0.0 , skipped ) ) ; skipped = 0.0 ; } render ( list , index ) ; } if skipped > 0.0 { list . shared_allocate_space ( Vec2 :: new ( 0.0 , skipped ) ) ; } } ) ; }"
  ],
  [
    "ui_layout.rs",
    "paint_search_result_text",
    "{ let mut job = egui :: text :: LayoutJob :: simple ( text . to_owned ( ) , font , ink , rect . width ( ) . max ( 1.0 ) ) ; job . wrap . max_rows = max_rows ; job . wrap . break_anywhere = true ; let galley = ui . fonts_mut ( | fonts | fonts . layout_job ( job ) ) ; let left = if centered { rect . center ( ) . x - galley . size ( ) . x * 0.5 } else { rect . left ( ) } ; let origin = egui :: pos2 ( left , rect . center ( ) . y - galley . size ( ) . y * 0.5 ) ; let clipped = galley . elided || galley . size ( ) . x > rect . width ( ) || galley . size ( ) . y > rect . height ( ) ; ui . painter ( ) . with_shared_clip ( rect . intersect ( ui . clip_rect ( ) ) ) . galley ( origin , galley , ink ) ; clipped }"
  ],
  [
    "ui_layout.rs",
    "search_result_height",
    "{ 2.0 * theme :: SPACE_8 + form_count . max ( 2 ) as f32 * ADDRESS_RESULT_LINE + if similar { ADDRESS_RESULT_LINE } else { 0.0 } }"
  ],
  [
    "ui_layout.rs",
    "search_action_width",
    "{ [ \"검색\" , \"다시 검색\" ] . into_iter ( ) . map ( | text | crate :: button :: registry_action_width_at ( ctx , style , text , theme :: ButtonRole :: Standard , SEARCH_ACTION_WIDTH ) ) . fold ( 0.0 , f32 :: max ) }"
  ],
  [
    "ui_layout.rs",
    "search_action_stacked",
    "{ width < button_width + theme :: SPACE_8 + 120.0 }"
  ],
  [
    "ui_layout.rs",
    "search_action_height",
    "{ height + if stacked { theme :: SPACE_8 + theme :: ACTION_STANDARD_HEIGHT } else { 0.0 } }"
  ],
  [
    "ui_layout.rs",
    "search_body",
    "{ let button_width = search_action_width ( ui . ctx ( ) , ui . style ( ) ) ; let stacked = search_action_stacked ( ui . available_width ( ) , button_width ) ; let list_height = ( height - search_action_height ( theme :: INPUT_HEIGHT , stacked ) - theme :: ACTION_STANDARD_HEIGHT - 2.0 * theme :: SPACE_8 ) . max ( 1.0 ) ; fixed_row ( ui , Vec2 :: new ( ui . available_width ( ) , height ) , Layout :: top_down ( Align :: Min ) , | body | contents ( body , list_height , button_width ) ) . 1 }"
  ],
  [
    "ui_layout.rs",
    "search_action_row",
    "{ let width = ui . available_width ( ) . max ( 1.0 ) ; let stacked = search_action_stacked ( width , button_width ) ; let action_width = button_width . min ( width ) ; let leading_width = if stacked { width } else { ( width - action_width - theme :: SPACE_8 ) . max ( 1.0 ) } ; let layout = if stacked { Layout :: top_down ( Align :: Min ) } else { Layout :: left_to_right ( Align :: Center ) } ; let result = fixed_row ( ui , Vec2 :: new ( width , search_action_height ( height , stacked ) ) , layout , | row | { row . spacing_mut ( ) . item_spacing . x = 0.0 ; draw ( row , leading_width , action_width ) } ) . 1 ; ui . add_space ( theme :: SPACE_8 ) ; result }"
  ],
  [
    "ui_layout.rs",
    "search_input_row",
    "{ search_action_row ( ui , theme :: INPUT_HEIGHT , button_width , | row , leading , width | { fixed_row ( row , Vec2 :: new ( leading , theme :: INPUT_HEIGHT ) , Layout :: left_to_right ( Align :: Center ) , | slot | { let response = slot . add_enabled_ui ( editable , | slot | crate :: input :: suggestion_text_field_with_hint ( slot , query ( state ) , leading , editor_id , ime_guard , \"도로명, 지번, 건물명, 우편번호 검색\" , false ) ) . inner ; if focus { response . request_focus ( ) ; } after_edit ( state , response . changed ( ) ) ; } ) ; row . add_space ( theme :: SPACE_8 ) ; crate :: button :: action_with_min_width ( row , \"검색\" , theme :: ButtonRole :: Standard , enabled ( state ) , width ) . clicked ( ) } ) }"
  ],
  [
    "ui_layout.rs",
    "search_status_row",
    "{ let ink = if has_error { theme :: message_ink ( theme :: MessageInkRole :: Danger ) } else { theme :: text_ink ( theme :: TextRole :: Metadata , theme :: TextState :: Normal ) } ; fixed_status_slot ( ui , ui . available_width ( ) , theme :: ACTION_STANDARD_HEIGHT , Some ( status ) , Some ( status ) , ink ) ; ui . add_space ( theme :: SPACE_8 ) ; }"
  ],
  [
    "ui_layout.rs",
    "search_detail_header",
    "{ search_action_row ( ui , theme :: ACTION_STANDARD_HEIGHT , button_width , | row , leading , width | { fixed_row ( row , Vec2 :: new ( leading , theme :: ACTION_STANDARD_HEIGHT ) , Layout :: left_to_right ( Align :: Center ) , | slot | { slot . add ( truncated_label ( typography :: address_detail_metadata ( postcode ) ) ) ; let status = if checking { Some ( \"선택 주소 확인 중…\" ) } else { error } ; fixed_status_slot ( slot , slot . available_width ( ) , theme :: ACTION_STANDARD_HEIGHT , status , status , if error . is_some ( ) { theme :: message_ink ( theme :: MessageInkRole :: Danger ) } else { theme :: text_ink ( theme :: TextRole :: Metadata , theme :: TextState :: Normal ) } ) ; } ) ; row . add_space ( theme :: SPACE_8 ) ; crate :: button :: action_with_min_width ( row , \"다시 검색\" , theme :: ButtonRole :: Standard , enabled , width ) . clicked ( ) } ) }"
  ],
  [
    "ui_layout.rs",
    "search_detail_field",
    "{ let width = ui . available_width ( ) . max ( 1.0 ) ; let ink = theme :: text_ink ( theme :: TextRole :: Value , theme :: TextState :: Normal ) ; let base_galley = typography :: address_detail_primary_galley ( ui , base , width ) ; let ( rect , _ ) = ui . shared_allocate_exact_size ( Vec2 :: new ( width , base_galley . size ( ) . y ) , Sense :: hover ( ) ) ; ui . painter ( ) . galley ( rect . min , base_galley , ink ) ; if ! building . is_empty ( ) { ui . add_space ( theme :: SPACE_4 ) ; ui . add ( egui :: Label :: new ( typography :: address_detail_metadata ( building ) ) . wrap ( ) ) ; } ui . add_space ( theme :: SPACE_8 ) ; let label = if required { \"상세주소 (필수)\" } else { \"상세주소\" } ; ui . add ( egui :: Label :: new ( typography :: address_detail_metadata ( label ) ) . wrap ( ) ) ; ui . add_space ( theme :: SPACE_4 ) ; input ( ui , width ) }"
  ],
  [
    "ui_layout.rs",
    "search_detail_form",
    "{ ui . scope ( | form | { form . spacing_mut ( ) . item_spacing . y = 0.0 ; let back = search_detail_header ( form , postcode , ! editable , error , editable && ! ime_guard , button_width ) ; let missing = required && detail . trim ( ) . is_empty ( ) ; let response = search_detail_field ( form , base , building , required , | row , width | { row . add_enabled_ui ( editable , | row | crate :: input :: suggestion_text_field_with_hint ( row , detail , width , detail_id , ime_guard , \"상세주소를 입력하세요.\" , missing ) ) . inner } ) ; ( back , response ) } ) . inner }"
  ],
  [
    "ui_layout.rs",
    "search_detail_geometry",
    "{ let button_width = search_action_width ( ctx , & ctx . style ( ) ) ; let content_width = crate :: scrollbar :: fixed_form_content_width ( ( modal_width - 2.0 * theme :: MODAL_MASTER_CONTENT_INSET ) . max ( 1.0 ) ) ; let stacked = search_action_stacked ( content_width , button_width ) ; let ( primary_line , secondary_line ) = typography :: address_detail_line_heights ( ) ; let lines = if content_width < 240.0 { 4.0 } else if content_width < 400.0 { 3.0 } else { 2.0 } ; let height = search_action_height ( theme :: ACTION_STANDARD_HEIGHT , stacked ) + theme :: SPACE_8 + lines * primary_line + theme :: SPACE_8 + theme :: INPUT_HEIGHT + 2.0 * theme :: SPACE_4 + 2.0 * secondary_line ; ( height , button_width ) }"
  ],
  [
    "ui_layout.rs",
    "search_result_row",
    "{ let width = ui . available_width ( ) . max ( 1.0 ) ; let ( rect , _ ) = ui . shared_allocate_exact_size ( Vec2 :: new ( width , search_result_height ( lines . len ( ) , similar ) ) , Sense :: hover ( ) ) ; let pad = theme :: SPACE_8 . min ( width * 0.045 ) ; let zip_width = 64.0 _f32 . min ( width * 0.25 ) ; let building_width = ( width * 0.22 ) . clamp ( 48.0 , 164.0 ) . min ( width * 0.30 ) ; let zip = Rect :: from_min_max ( rect . min + Vec2 :: new ( pad , pad ) , egui :: pos2 ( rect . left ( ) + pad + zip_width , rect . bottom ( ) - pad ) ) ; let building_rect = Rect :: from_min_max ( egui :: pos2 ( rect . right ( ) - building_width , rect . top ( ) + pad ) , rect . max - Vec2 :: new ( pad , pad ) ) ; let left = zip . right ( ) + pad ; let divider = building_rect . left ( ) - pad ; let right = ( divider - pad ) . max ( left ) ; let value = theme :: text_ink ( theme :: TextRole :: Value , theme :: TextState :: Normal ) ; let secondary = theme :: text_ink ( theme :: TextRole :: Metadata , theme :: TextState :: Normal ) ; let targets = lines . iter ( ) . enumerate ( ) . map ( | ( index , line ) | { let top = rect . top ( ) + pad + index as f32 * ADDRESS_RESULT_LINE ; let bottom = top + ADDRESS_RESULT_LINE ; let hit = if index == 0 { rect } else { Rect :: from_min_max ( egui :: pos2 ( left - pad , top ) , egui :: pos2 ( divider , if ! similar && index + 1 == lines . len ( ) { rect . bottom ( ) } else { bottom } ) ) } ; ui . interact ( hit , line . id , if enabled { Sense :: click ( ) } else { Sense :: hover ( ) } ) } ) . collect :: < Vec < _ > > ( ) ; if enabled && targets . iter ( ) . any ( | response | response . contains_pointer ( ) ) { crate :: highlight :: paint ( ui , rect , crate :: highlight :: Geometry :: TableRow , crate :: highlight :: Role :: RowHover ) ; } let mut responses = Vec :: with_capacity ( lines . len ( ) ) ; for ( index , ( line , response ) ) in lines . iter ( ) . zip ( targets ) . enumerate ( ) { let top = rect . top ( ) + pad + index as f32 * ADDRESS_RESULT_LINE ; let bottom = top + ADDRESS_RESULT_LINE ; if line . selected { crate :: highlight :: paint ( ui , response . rect , crate :: highlight :: Geometry :: TableRow , crate :: highlight :: Role :: Selected ) ; } else if enabled && response . has_focus ( ) { crate :: highlight :: paint_outline ( ui . painter ( ) , response . rect , crate :: highlight :: Geometry :: TableRow , crate :: highlight :: Role :: Focus ) ; } let text_rect = Rect :: from_min_max ( egui :: pos2 ( left , top ) , egui :: pos2 ( right , bottom ) ) ; let text = if line . primary { std :: borrow :: Cow :: Borrowed ( line . address ) } else { std :: borrow :: Cow :: Owned ( format ! ( \"{}  {}\" , line . caption , line . address ) ) } ; let overflow = paint_search_result_text ( ui , text_rect , & text , if line . primary { typography :: address_detail_primary_font ( ) } else { typography :: body_font ( ) } , if line . primary { value } else { secondary } , 1 , false ) ; responses . push ( overflow_tooltip ( response , overflow , & text ) ) ; } if ! first { crate :: table :: paint_management_table_row_rule ( ui . painter ( ) , Rect :: from_min_max ( rect . min - Vec2 :: new ( 0.0 , 1.0 ) , egui :: pos2 ( rect . right ( ) , rect . top ( ) ) ) ) ; } let build_divider = Rect :: from_min_max ( egui :: pos2 ( divider , building_rect . top ( ) ) , egui :: pos2 ( divider , building_rect . bottom ( ) ) ) ; ui . painter ( ) . vline ( build_divider . left ( ) , build_divider . y_range ( ) , ui . visuals ( ) . widgets . noninteractive . bg_stroke ) ; let _ = paint_search_result_text ( ui , zip , postcode , typography :: body_font ( ) , value , 1 , true ) ; if similar { let note = Rect :: from_min_max ( egui :: pos2 ( left , rect . bottom ( ) - pad - ADDRESS_RESULT_LINE ) , egui :: pos2 ( right , rect . bottom ( ) - pad ) ) ; let _ = paint_search_result_text ( ui , note , \"유사한 주소\" , typography :: metadata_font ( ) , secondary , 1 , false ) ; } if ! building . is_empty ( ) { let overflow = paint_search_result_text ( ui , building_rect , building , typography :: body_font ( ) , value , 2 , false ) ; if overflow { let response = ui . interact ( building_rect , ui . id ( ) . with ( ( lines [ 0 ] . id , \"building\" ) ) , Sense :: hover ( ) ) ; let _ = overflow_tooltip ( response , true , building ) ; } } responses }"
  ],
  [
    "ui_layout.rs",
    "fixed_status_slot",
    "{ let width = width . min ( ui . available_width ( ) ) . max ( 0.0 ) ; let ( rect , ( ) ) = fixed_row ( ui , Vec2 :: new ( width , height ) , Layout :: left_to_right ( Align :: Center ) , | slot | { if let Some ( text ) = display . filter ( | text | ! text . trim ( ) . is_empty ( ) ) { let label = typography :: status ( text , color ) ; let natural = egui :: WidgetText :: from ( label . clone ( ) ) . into_galley ( slot , Some ( egui :: TextWrapMode :: Extend ) , f32 :: INFINITY , egui :: TextStyle :: Body ) ; let overflow = text_exceeds_rect ( natural . size ( ) , slot . available_rect_before_wrap ( ) . intersect ( slot . clip_rect ( ) ) ) ; let response = slot . add ( if tooltip . is_some ( ) { truncated_label_for_explicit_tooltip ( label ) } else { truncated_label ( label ) } ) ; if let Some ( tooltip ) = tooltip { let detail = if color == theme :: message_ink ( theme :: MessageInkRole :: Danger ) { crate :: user_error :: display ( \"status\" , tooltip ) } else { std :: borrow :: Cow :: Borrowed ( tooltip ) } ; overflow_tooltip ( response , overflow , detail . as_ref ( ) ) ; } } } ) ; rect }"
  ],
  [
    "address_search_popup.rs",
    "detail_controls",
    "{ let Some ( ( _ , item ) ) = self . selected . and_then ( | i | self . items . get ( i ) ) else { return false } ; let Some ( base ) = self . form . address ( item ) else { return false } ; let editable = ! self . selection_locked ( ) ; let required = self . detail_pending ; let postcode = if item . postcode . is_empty ( ) { \"미등록\" } else { item . postcode . as_str ( ) } ; let ( back , response ) = ui_layout :: search_detail_form ( ui , postcode , base , item . building . as_str ( ) , self . verify_error . as_deref ( ) , & mut self . detail_address , detail_id , editable , ime_guard , required , button_width ) ; if editable && self . focus_detail { response . request_focus ( ) ; response . scroll_to_me ( None ) ; self . focus_detail = false ; } back }"
  ],
  [
    "typography.rs",
    "address_detail_primary_font",
    "{ FontId :: proportional ( FONT_SECTION_HEADING ) }"
  ],
  [
    "typography.rs",
    "address_detail_line_heights",
    "{ ( spec ( Role :: Section ) . line , spec ( Role :: FieldLabel ) . line ) }"
  ],
  [
    "typography.rs",
    "address_detail_primary_galley",
    "{ let format = egui :: TextFormat { font_id : address_detail_primary_font ( ) , color : text_ink ( TextRole :: Value , TextState :: Normal ) , line_height : Some ( address_detail_line_heights ( ) . 0 ) , . . Default :: default ( ) } ; let mut job = egui :: text :: LayoutJob :: single_section ( text . to_owned ( ) , format ) ; job . wrap . max_width = width ; ui . fonts_mut ( | fonts | fonts . layout_job ( job ) ) }"
  ],
  [
    "typography.rs",
    "address_detail_metadata",
    "{ RichText :: new ( text ) . size ( FONT_COMPACT_SECONDARY_TEXT ) . line_height ( Some ( address_detail_line_heights ( ) . 1 ) ) . color ( text_ink ( TextRole :: Label , TextState :: Normal ) ) }"
  ],
  [
    "button/mod.rs",
    "registry_action_width",
    "{ registry_action_width_at ( ui . ctx ( ) , ui . style ( ) , label , role , minimum ) }"
  ],
  [
    "button/mod.rs",
    "registry_action_width_at",
    "{ assert ! ( matches ! ( role , ButtonRole :: Standard | ButtonRole :: Danger ) ) ; let caption = egui :: WidgetText :: from ( typography :: action_label ( label , action_font_size ( role ) , action_important ( role , false ) , Color32 :: PLACEHOLDER ) ) ; let galley = caption . into_galley_impl ( ctx , style , egui :: text :: TextWrapping :: no_max_width ( ) , egui :: TextStyle :: Button . into ( ) , egui :: Align :: Center ) ; ( galley . size ( ) . x + 2.0 * action_padding_x ( role ) + 2.0 * style . spacing . icon_spacing ) . max ( minimum ) . ceil ( ) }"
  ]
];
const addressDetailConstants=[
  [
    "theme.rs",
    "pub const ADDRESS_DETAIL_MODAL_WIDTH: f32 = 660.0;"
  ],
  [
    "typography.rs",
    "const FONT_SECTION_HEADING: f32 = 16.0;"
  ],
  [
    "typography.rs",
    "pub const FONT_BODY: f32 = 14.0;"
  ],
  [
    "ui_layout.rs",
    "input(ui,width)"
  ],
  [
    "ui_layout.rs",
    "let label=if required{\"상세주소 (필수)\"}else{\"상세주소\"};"
  ]
];
const addressDetailPrelude="let detail_stage=self.detail_open;\n        let width=if detail_stage{\n            popup::modal_bounded_content_width(work_area.width(),theme::ADDRESS_DETAIL_MODAL_WIDTH)\n        }else{popup::modal_wide_content_width(work_area.width())};\n        let (body_height,detail_button_width)=if detail_stage{\n            let (preferred,button_width)=ui_layout::search_detail_geometry(ctx,width);\n            (preferred.min(popup::modal_editor_body_max_height(work_area.height())),button_width)\n        }else{(popup::modal_editor_body_max_height(work_area.height().min(PREFERRED_HEIGHT)),0.0)};\n        let height=body_height+theme::MODAL_HEADER_HEIGHT+\n            theme::MODAL_MASTER_WORKSPACE_GAP+popup::modal_workspace_footer_reserve();\n        ";
const addressDetailShowCalls=[
  "let width=",
  "let height=",
  "let (body_height,detail_button_width)=",
  "window.fixed_size(Vec2::new(width,height))",
  "master.fixed_form_region(\"address-detail\",body_height,|form|self.detail_controls(form,detail_id,guard,detail_button_width))",
  "ui_layout::search_body(body,body_height,|body,list_height,button_width|{",
  "ui_layout::search_input_row(body,self,button_width,editor_id,editable,guard,focus,",
  "ui_layout::search_status_row(body,&status,self.error.is_some())",
  "let editable=!self.selection_locked(); let focus=self.focus_search;",
  "|state|&mut state.query,|state,changed|{state.focus_search=false;if changed{state.changed();step=None;result_enter=false;}},|state|!state.selection_locked()&&!state.query.trim().is_empty()&&!guard&&!state.job.pending()",
  "ui_layout::search_result_viewport(body,list_height,"
];
const addressDetailMutations=[
  ["ui_layout.rs","search_input_row","after_edit(state,response.changed());","after_edit(state,false);"],
  ["ui_layout.rs","search_input_row","slot.add_enabled_ui(editable,|slot|","slot.add_enabled_ui(true,|slot|"],
  ["ui_layout.rs","search_status_row","let ink=if has_error{","let ink=if false{"],
  ["address_search_popup.rs","show","|state|&mut state.query,|state,changed|","|state|&mut state.query,|state,_changed|"],
  ["address_search_popup.rs","show","self.error.is_some()","false"],
  ["ui_layout.rs","search_detail_form","row.add_enabled_ui(editable,|row|","row.add_enabled_ui(true,|row|"],
  ["ui_layout.rs","search_detail_form","detail,width,detail_id,ime_guard,","detail,width+500.0,detail_id,ime_guard,"],
  ["ui_layout.rs","search_detail_form","!editable,error,editable&&!ime_guard,button_width","!editable,error,true,button_width"],
  ["address_search_popup.rs","detail_controls","&mut self.detail_address,detail_id,editable,ime_guard,required,button_width","&mut self.detail_address,detail_id,editable,ime_guard,false,button_width"],
  [
    "ui_layout.rs","search_detail_field",
    "input(ui,width)",
    "input(ui,width.min(260.0))"
  ],
  [
    "ui_layout.rs","search_detail_field",
    "input(ui,width)",
    "{let _=input(ui,width);unreachable!()}"
  ],
  [
    "typography.rs","",
    "const FONT_SECTION_HEADING: f32 = 16.0;",
    "const FONT_SECTION_HEADING: f32 = 14.0;"
  ],
  [
    "typography.rs","address_detail_primary_galley",
    "color:text_ink(TextRole::Value,TextState::Normal),\n        line_height:Some(address_detail_line_heights().0),",
    "color:text_ink(TextRole::Metadata,TextState::Normal),\n        line_height:Some(address_detail_line_heights().0),"
  ],
  [
    "ui_layout.rs","search_detail_field",
    "ui.add_space(theme::SPACE_4);\n        ui.add(egui::Label::new(typography::address_detail_metadata(building)).wrap());",
    "ui.add_space(48.0);\n        ui.add(egui::Label::new(typography::address_detail_metadata(building)).wrap());"
  ],
  [
    "ui_layout.rs","search_detail_field",
    "let label=if required",
    "let label=if false&&required"
  ],
  [
    "address_search_popup.rs","show",
    "let editor_id=Id::new((WINDOW,\"query\"));",
    "let width=popup::modal_wide_content_width(work_area.width());\n        let editor_id=Id::new((WINDOW,\"query\"));"
  ],
  [
    "ui_layout.rs","search_action_stacked",
    "width<button_width+theme::SPACE_8+120.0",
    "false"
  ],
  [
    "ui_layout.rs","fixed_status_slot",
    "let label=typography::status(text,color);",
    "let label=typography::caption(text);"
  ],
  [
    "ui_layout.rs","search_detail_geometry",
    "search_action_height(theme::ACTION_STANDARD_HEIGHT,stacked)+theme::SPACE_8\n        +lines*primary_line",
    "0.0+theme::SPACE_8\n        +lines*primary_line"
  ],
  [
    "ui_layout.rs","search_detail_form",
    "form.spacing_mut().item_spacing.y=0.0;",
    "form.spacing_mut().item_spacing.y=12.0;"
  ],
  [
    "theme.rs","",
    "pub const ADDRESS_DETAIL_MODAL_WIDTH: f32 = 660.0;",
    "pub const ADDRESS_DETAIL_MODAL_WIDTH: f32 = 880.0;"
  ],
  [
    "address_search_popup.rs","show",
    "let editor_id=Id::new((WINDOW,\"query\"));",
    "let editor_id=Id::new((WINDOW,\"query\")); let height=600.0;"
  ],
  [
    "address_search_popup.rs","show",
    "search_input_row(body,self,button_width,",
    "search_input_row(body,self,500.0,"
  ],
  [
    "address_search_popup.rs","show",
    "search_result_viewport(body,list_height,",
    "search_result_viewport(body,list_height+100.0,"
  ],
  [
    "ui_layout.rs","search_input_row",
    "slot,query(state),leading,editor_id,ime_guard,",
    "slot,query(state),leading+500.0,editor_id,ime_guard,"
  ],
  [
    "address_search_popup.rs","show",
    "search_status_row(body,&status,self.error.is_some())",
    "search_status_row(body,&status,false)"
  ],
  [
    "address_search_popup.rs","show",
    "self.detail_controls(form,detail_id,guard,detail_button_width)",
    "self.detail_controls(form,detail_id,guard,500.0)"
  ],
  [
    "ui_layout.rs","search_body",
    "contents(body,list_height,button_width)).1",
    "contents(body,list_height+100.0,button_width)).1"
  ],
  [
    "ui_layout.rs","search_detail_geometry",
    "let stacked=search_action_stacked(content_width,button_width);",
    "let stacked=true;"
  ],
  [
    "typography.rs","address_detail_primary_galley",
    "line_height:Some(address_detail_line_heights().0),",
    "line_height:Some(60.0),"
  ]
];
function auditAddressDetailHierarchy(source,file){
  const code=contractValues(source),scopes=functionScopes(code,delimiterPairs(code));
  const hits=[],flag=rule=>hits.push({line:1,rule:"address detail hierarchy: "+rule});
  for(const [path,name,body] of addressDetailOwners){
    if(path===file&&code.filter((_,i)=>scopes[i]===name).join(" ")!==body)flag(name+" owner changed");
  }
  for(const [path,pattern] of addressDetailConstants){
    if(path===file&&contractCount(code,pattern)!==1)flag("requires "+pattern);
  }
  if(file==="address_search_popup.rs"){
    const show=code.filter((_,i)=>scopes[i]==="show");
    if(contractCount(show,addressDetailPrelude+" let editor_id=Id::new((WINDOW,\"query\"));")!==1)
      flag("popup geometry prelude changed");
    for(const call of addressDetailShowCalls)if(contractCount(show,call)!==1)flag("geometry consumption requires "+call);
  }
  return hits;
}
// Locate a mutation in its actual production owner, not by file-wide text
// uniqueness. Check the raw edit against the exact scoped token delta so a
// matching comment, test item or unrelated function cannot substitute for it.
function addressDetailMutation(source,file,owner,before,after){
  const code=contractValues(source),scopes=functionScopes(code,delimiterPairs(code));
  const want=contractValues(before),changed=contractValues(after),positions=[];
  const label=file+":"+(owner||"<module>")+" "+before;
  assert.ok(want.length>0,"empty address detail mutation anchor "+label);
  for(let i=0;i+want.length<=code.length;i++){
    if(want.every((token,j)=>code[i+j]===token&&scopes[i+j]===owner))positions.push(i);
  }
  assert.equal(positions.length,1,"address detail scoped mutation anchor "+label);
  const at=positions[0],expected=[...code.slice(0,at),...changed,...code.slice(at+want.length)];
  const candidates=[];
  for(let i=source.indexOf(before);i!==-1;i=source.indexOf(before,i+before.length)){
    const candidate=source.slice(0,i)+after+source.slice(i+before.length);
    const actual=contractValues(candidate);
    if(actual.length===expected.length&&actual.every((token,j)=>token===expected[j]))candidates.push(candidate);
  }
  assert.equal(candidates.length,1,"address detail raw mutation anchor "+label);
  return candidates[0];
}
function addressDetailHierarchySelfTest(root){
  const files=new Set([...addressDetailOwners,...addressDetailConstants].map(([file])=>file));
  const sources=new Map();
  for(const file of files){
    const source=readFileSync(resolve(root,"egui-app/src",file),"utf8").replace(/\r\n/g,"\n");
    sources.set(file,source);
    assert.equal(auditAddressDetailHierarchy(source,file).length,0,"address detail positive "+file);
  }
  for(const [file,owner,before,after] of addressDetailMutations){
    const source=sources.get(file);
    const candidate=addressDetailMutation(source,file,owner,before,after);
    const hits=auditAddressDetailHierarchy(candidate,file);
    assert.ok(hits.some(hit=>owner==="show"
      ? /address detail hierarchy: (popup geometry prelude changed|geometry consumption requires )/.test(hit.rule)
      : owner ? hit.rule==="address detail hierarchy: "+owner+" owner changed"
      : hit.rule.startsWith("address detail hierarchy: requires ")),
      "address detail mutation escaped its owner "+file+":"+owner+" "+before);
  }
  const sample="fn other(){let ink=if has_error{1}else{0};} fn target(){let ink=if has_error{1}else{0};}";
  const anchor="let ink=if has_error{",edit="let ink=if false{";
  const decoys="// "+anchor+"\n#[cfg(test)] mod probes{fn target(){"+anchor+"1}else{0};}}\n";
  assert.equal(addressDetailMutation(decoys+sample,"sample.rs","target",anchor,edit),
    decoys+sample.replace("fn target(){"+anchor,"fn target(){"+edit));
  assert.throws(()=>addressDetailMutation(sample.replace("fn target(){","fn target(){"+anchor+"1}else{0};"),
    "sample.rs","target",anchor,edit),/scoped mutation anchor/);
  assert.throws(()=>addressDetailMutation(sample,"sample.rs","missing",anchor,edit),/scoped mutation anchor/);
  console.log("ADDRESS_DETAIL_HIERARCHY_SELFTEST",addressDetailMutations.length);
  console.log("ADDRESS_DETAIL_SCOPED_ANCHOR_SELFTEST",3);
}


function main(){
  const selection=selectedContracts(process.argv.slice(2));
  const root=resolve(fileURLToPath(new URL("..",import.meta.url)));
  if(selection){auditSelectedContracts(root,selection);return;}
  addressDetailHierarchySelfTest(root);
  compositionAdmissionSelfTest();
  measuredFormOwnershipSelfTest();
  maximumFormHeightSelfTest(root);
  enforcementPolicySelfTest();
  settingsSectionSelfTest();
  globImportSelfTest();
  forwardingContractSelfTest();
  visibilityContractSelfTest();
  colorOwnershipSelfTest();
  highlightSelfTest();
  managedLayoutSelfTest();
  dependencyBoundarySelfTest();
  selfTest();
  migratedManifestSelfTest();
  sectionTitleSelfTest();
  navigationStripSelfTest();
  designTokenSelfTest();
  compositeSelfTest();
  contextLockSelfTest();
  cardHeightSelfTest();
  indirectCardHeightSelfTest();
  cardWidthSelfTest();
  standingUiCopySelfTest();
  if(process.argv.includes("--self-test"))return;
  const files=walkRustFiles(resolve(root,"egui-app/src"));
  const baselineCopy=uiCopyBaselineReader(root);
  const baselineIhc=uiCopyBaselineReader(root,ihcCompositionBaseline);
  let failures=0,advisories=0;
  const graph=new Map(),compositionFiles=new Set();
  const contractSources=new Map(),tableContexts=new Map(),tableFiles=requiredTableContractFiles();
  const contractFiles=new Set([...requiredContractFiles(["B","C","D"]),...registryInputContractFiles]);
  const advise=(file,rule)=>{advisories++;console.warn("ADVISORY: "+file+" "+rule);};
  for(const path of files){
    const file=relative(resolve(root,"egui-app/src"),path).replaceAll("\\","/");
    const source=readFileSync(path,"utf8").replace(/\r\n/g,"\n");
    if(source.startsWith("#![cfg(test)]"))continue;
    const beforeCopy=baselineCopy(file,source);
    for(const hit of [...auditUiCopy(source,file,beforeCopy),...auditStandingUiCopy(source,file,beforeCopy)]){
      failures++;console.error(file+":"+hit.line+" "+hit.rule);
    }
    const compositionBefore=baselineIhc(file,source);
    compositionFiles.add(file);
    if(contractFiles.has(file))contractSources.set(file,source);
    if(tableFiles.has(file))tableContexts.set(file,tableParse(source,file));
    const owner=dependencyOwner(file);
    // Merge all production submodules instead of overwriting their root.
    // Explicit regression-test files are not production dependencies.
    if(dependencyOwners.has(owner)&&!/(?:^|\/)(?:regression_tests|tests)\.rs$/.test(file)){
      const deps=graph.get(owner)||new Set();
      for(const dep of sharedDependencies(source,owner,true))deps.add(dep);
      graph.set(owner,deps);
    }
    for(const hit of auditGlobImports(source)){failures++;console.error(file+":"+hit.line+" "+hit.rule);}
    for(const rule of forwardingContractViolations(source,file)){failures++;console.error(file+": "+rule);}
    for(const rule of visibilityContractViolations(source,file)){failures++;console.error(file+": "+rule);}
    for(const rule of designTokenViolations(source,file)){
      if(rule.startsWith("missing common token:"))advise(file,rule);
      else{failures++;console.error(file+": "+rule);}
    }
    const review=[];
    // Exact table call contracts run through CT-04-C below, including selected runs.
    for(const hit of [...audit(source,file,false,review,tableContexts.get(file)),...auditComposite(source,file,false,review,tableContexts.get(file),compositionBefore),...auditContextLocks(source,file),...auditCardHeights(source,file,review),...auditIndirectCardHeights(source,file),...auditCardWidths(source,file,review),...auditManagedLayout(source,file),...auditSettingsSectionContracts(source,file),...auditMaximumFormHeight(source,file),...auditAddressDetailHierarchy(source,file),...auditSectionTitle(source,file),...auditMeasuredFormOwnership(source,file),...auditNavigationStrip(source,file),...auditHighlight(source,file,false),...auditColorOwnership(source,file)]){
      // These are absence/fingerprint heuristics, not proof of a bypass.
      if(/^(?:workbook menu must use|settlement KPI geometry belongs|freight managed form\/cell entry missing)/.test(hit.rule))advise(file+":"+hit.line,hit.rule);
      else{failures++;console.error(file+":"+hit.line+" "+hit.rule);}
    }
    for(const hit of review)advise(file+":"+hit.line,hit.rule);
  }
  for(const [scope,contract] of Object.entries(compositeContracts))if(contract[compositionStrict]&&!compositionFiles.has(scope.split(":")[0])){
    failures++;console.error("Missing production composition source: "+scope);
  }
  for(const rule of auditMigratedSourceContracts(contractSources,["B","C","D"],tableContexts).failures){failures++;console.error(rule);}
  const registryFailures=auditRegistryInputContracts(contractSources);
  for(const rule of registryFailures){failures++;console.error(rule);}
  if(registryFailures.length===0){
    try{registryInputMutationSelfTest(contractSources);}
    catch(error){failures++;console.error("HL registry mutation self-test: "+error.message);}
  }
  for(const cycle of dependencyCycles(graph)){
    failures++;console.error("shared UI dependency cycle: "+cycle.join(" -> "));
  }
  for(const [owner,deps] of graph){
    for(const rule of dependencyBoundaryViolations(owner,deps)){
      failures++;console.error("shared UI dependency boundary: "+rule);
    }
  }
  console.log("EGUI_SHARED_UI_AUDIT",JSON.stringify({files:files.length,failures,advisories}));
  if(failures)process.exitCode=1;
}
if(process.argv[1]&&resolve(process.argv[1])===fileURLToPath(import.meta.url))main();
