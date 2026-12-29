//! Shared, UI-independent relational snapshot hydration for schema v2.
//!
//! Both the legacy Tauri host and the egui host must reconstruct exactly the
//! same business objects from the same SQLite rows. The caller owns the
//! connection; only explicitly invoked write_v2_snapshot commits changes.
//! Database selection, schema creation and migration remain host-owned.

// Native catalog modules are compiled both inside this shared crate and
// inside the Tauri/parity hosts. Resolve their shared names consistently.
extern crate self as bando_data_access;

use rusqlite::Connection;
use serde_json::Value;
use std::collections::HashMap;

mod validation;
// Read-only analysis interface for the upcoming validation planner.
pub mod change_set;
pub mod validation_dependencies;
pub mod validation_gate;
mod validation_transitions;
mod validation_policy;
mod category_assignment;
pub use category_assignment::{validate_product_assignment,validate_category_transition,MAX_CATEGORY_DEPTH,business_catalog_key,product_catalog_key,category_root_id,catalog_roots,catalog_categories,catalog_group_for_category,catalog_group_name,catalog_groups,resolve_catalog_group,validate_product_catalog_identity,validate_catalog_bootstrap};
mod relational_write;
mod storage;
pub mod notification_store;
pub mod excel_aggregate_jobs;
pub mod workflow_events;
pub mod workflow_state;
mod client_commands;
mod product_commands;
mod settings_commands;
// Keep the original business_core module names: nested native manual
// classification rules resolve super::super::recognition.
#[path = "../../../crates/bando-data-access/src/business_core/rules/mod.rs"]
mod rules;
pub use rules::terminology;
pub use rules::shipping::{INITIAL_BASIS_STARTED_AT,registered_dispatch_location,dispatch_tariff_matches,dispatch_location_label,resolve_product_dispatch_location,active_dispatch_location,
    shipping_group_origin,shipping_group_id_at,set_shipping_group_at,combination_origin,dispatch_basis,dispatch_basis_rows};
pub use rules::{dispatch_mode,queue_dispatch_mode};
#[path = "../../../crates/bando-data-access/src/business_core/recognition/mod.rs"]
mod recognition;
pub use recognition::{category_evidence,product_text_evidence};
pub use recognition::model::{CatalogIndex,CatalogProduct,model_key as recognition_model_key,model_names as recognition_model_names,
    norm_color as recognition_normalize_color,written_color as recognition_written_color};

// Native egui callers use the same compiled rules and recognition as the
// relational write boundary. Export only the existing host interfaces;
// these pure operations neither select databases nor grant write authority.
pub mod native_rules {
    pub use super::rules::{
        execute, terminology, catalog_membership, correction_message_header,
        correction_change_line, correction_fee_text, factory_conflict_message,
        ReceptionEditQuoteCache, vat_applies, reception_vat_coverage, billing_item_amount, sender_for_export,
        refresh_pending_freight_preview, install_document_review,
        refresh_material_states_display, is_direct_shipment, legacy_direct_payment, external_payment_covered, bank_notice_shipments, direct_shipment_party, reception_retail_party,
        workflow_party, directory_account, directory_business_name, retail_order_display_name, quantity_user_approved, scope_recognition_rows_for_order,
        scope_reception_edit_ids, scope_manual_model_ids, manual_amount,
        applied_manual_freight, valid_quick_phone, queue_dispatch_mode, official_remote_locality,
        reception_dispatch_basis, resolve_reception_dispatch,
        resolve_reception_sales_channel, validate_first_confirmation_terms, validate_first_confirmation_senders,
    };
    pub use super::rules::factory_reply::{factory_reply_matches_shipment,valid_tracking};
    pub use super::rules::pricing::{line_vat_amounts,line_vat_charge_amounts,reception_managed_vat_preview_line,
        effective_registered_reception_price_tier,registered_reception_uses_client_special_prices};
    pub use super::rules::sales_channel_decision::{reception_sales_channel_decision,is_current_order};
    pub use super::rules::{sales_channel_decision,sales_channel_policy,sender_profile,amount_freight};
}
// Share the catalog search adapter with the egui query bridge.
pub mod native_client_search {
    pub use super::product_commands::catalog_clients::client_search::{execute,search};
}
/// Native recommendation entry points shared by the gateway and its benchmark.
pub mod native_catalog_recommendations {
    use super::product_commands::catalog_clients::queries;
    use super::recommendation_evidence::RecommendationSnapshot;
    use serde_json::Value;

    pub fn review_product_recommendations(payload:&Value)->Result<Value,String>{
        queries::execute("review_product_recommendations",payload)
    }

    pub fn review_prepared_recommendations(snapshot:RecommendationSnapshot,
        payload:&Value)->Result<Value,String>{
        if payload.get("clientId").and_then(Value::as_str).unwrap_or("")!=snapshot.client_id.as_str(){
            return Err("추천 거래처 범위 불일치".into());
        }
        Ok(queries::review_recommendations_with_evidence(&snapshot.catalog,payload,snapshot.evidence))
    }
}

pub mod native_recognition {
    pub use super::recognition::{
        execute, catalog_input_digest, initial_source_upper_bound,
        prepare_initial_fit_review, fit_snapshot_client_id, fit_confirmed_profiles_bound,
        analyze_order_with_stored_profiles, summarize_confirmation_with_comparison,
        compare_approval_observations, valid_used_order_evidence,
        verify_used_order_evidence, verify_used_order_evidence_many,
        InitialFitReview, BoundFitReview, StoredTypePolicy,
    };
}
mod reception_manual;
mod reception_commands;
mod recovery;
// Narrow compatibility entry points for the existing legacy host.
// No database path selection or new recovery policy here.
// Ordinary native builds cannot import this compatibility interface.
#[cfg(feature = "legacy-tauri-recovery")]
#[doc(hidden)]
pub mod legacy_host_recovery {
    use rusqlite::Connection;
    use serde_json::Value;

    pub fn active(conn: &Connection) -> Result<bool,String> {
        super::recovery::active(conn)
    }
    pub fn hydrate(conn: &Connection, state: &mut Value) -> Result<(),String> {
        super::recovery::hydrate(conn,state)
    }
    pub fn legacy_migrate_relational(conn: &mut Connection) -> Result<(),String> {
        super::recovery::migrate(conn)
    }
    pub fn verify(conn: &Connection) -> Result<(),String> {
        super::recovery::verify(conn)
    }
    pub fn enrich_product_names(state: &mut Value) -> Result<usize,String> {
        super::recovery::enrich_product_names(state)
    }
}
pub mod backup_service;
pub mod client_names;
pub mod product_colors;
pub mod recommendation_evidence;
pub mod audit_service;
pub mod shipping_action;
pub use validation::{
    valid_state, validate_brands, validate_clients,
    validate_message_templates, validate_provisional_product_notices, validate_provisional_notice_transition,
};
pub use relational_write::store_v2_relational;
pub use storage::{write_v2_snapshot,update_v2_snapshot,update_v2_snapshot_if_changed,update_v2_freight_snapshot,update_v2_shipment_snapshot,update_v2_factory_reply_snapshot,update_v2_factory_correction_snapshot};
pub use client_commands::{mutate_client_v2,mutate_client_checked_v2,preview_client_workbook,commit_client_workbook_v2,preview_client_address_review,commit_client_address_review_v2};
/// Shared catalog membership, independent of sale eligibility.
pub use rules::catalog_membership::{archived_product,active_catalog_record,registered_product,selectable_product,recommendable_product};
pub use product_commands::catalog_clients::{price_tiers,product_url_ok};
pub use product_commands::{patch_product_v2,patch_model_groups_v2,apply_product_price,
    preview_unified_product_workbook,management_scope_token};
pub use storage::{update_v2_entity_if_changed,write_v2_export_with_aggregate,is_factory_reply_revision_conflict};
pub(crate) use product_commands::validate_native_model_groups;
pub use rules::settings_accounts::{validate_client_directory,platform_allowed_for_transaction,CURRENT_PLATFORMS};
pub use settings_commands::{december_bando_pending_account_route,prepare_legacy_sales_routes,migrate_legacy_sales_routes,legacy_directory_upgrade_needed,apply_settings_changes,patch_settings_v2,patch_settings_v2_with_working_refs,reconcile_sender_address_metadata,validate_business_directory,account_identity,preview_account_transfer,apply_account_transfer,transfer_account_v2};
pub use settings_commands::{sender_reference_counts,legacy_sender,project_legacy_sender,validate_sender_transition,prepare_legacy_sender_correction,complete_edited_legacy_sender};
pub use reception_commands::commit_reception_v2;


fn read_entities(conn: &Connection, sql: &str) -> Result<Vec<Value>, String> {
    read_entities_with(conn,sql,[])
}

fn read_entities_with(conn:&Connection,sql:&str,params:impl rusqlite::Params)
    ->Result<Vec<Value>,String>{
    let mut stmt = conn.prepare(sql)
        .map_err(|_| "운영 업무자료 조회를 준비하지 못했습니다.".to_owned())?;
    let rows = stmt.query_map(params, |row| row.get::<_, String>(0))
        .map_err(|_| "운영 업무자료 조회에 실패했습니다.".to_owned())?;
    rows.map(|row| {
        let raw = row.map_err(|_| "운영 업무자료 행을 읽지 못했습니다.".to_owned())?;
        serde_json::from_str(&raw)
            .map_err(|_| "운영 업무자료 JSON 형식이 잘못되었습니다.".to_owned())
    }).collect()
}

fn read_children(
    conn: &Connection,
    sql: &str,
) -> Result<HashMap<String, Vec<Value>>, String> {
    read_children_with(conn,sql,[])
}

fn read_children_with(conn:&Connection,sql:&str,params:impl rusqlite::Params)
    ->Result<HashMap<String,Vec<Value>>,String>{
    let mut stmt = conn.prepare(sql)
        .map_err(|_| "운영 하위자료 조회를 준비하지 못했습니다.".to_owned())?;
    let rows = stmt.query_map(params, |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    }).map_err(|_| "운영 하위자료 조회에 실패했습니다.".to_owned())?;
    let mut grouped: HashMap<String, Vec<Value>> = HashMap::new();
    for row in rows {
        let (owner, raw) = row
            .map_err(|_| "운영 하위자료 행을 읽지 못했습니다.".to_owned())?;
        let child: Value = serde_json::from_str(&raw)
            .map_err(|_| "운영 하위자료 JSON 형식이 잘못되었습니다.".to_owned())?;
        grouped.entry(owner).or_default().push(child);
    }
    Ok(grouped)
}

fn attach(
    parents: &mut [Value],
    key: &str,
    mut children: HashMap<String, Vec<Value>>,
) -> Result<(), String> {
    for parent in parents {
        let id = parent.get("id").and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .ok_or("운영 자료의 ID가 누락되었습니다.")?.to_owned();
        let nested = children.remove(&id).unwrap_or_default();
        parent.as_object_mut()
            .ok_or("운영 자료 객체 형식이 잘못되었습니다.")?
            .insert(key.to_owned(), Value::Array(nested));
    }
    if !children.is_empty() {
        return Err("운영 업무자료에 소속되지 않은 하위 기록이 있습니다.".into());
    }
    Ok(())
}

const CORE_CLIENTS_SQL: &str = "SELECT payload FROM core_clients ORDER BY position,id";

/// The name-only client index has a deliberately smaller read budget than
/// the operational snapshot. Share these limits with the egui JSON index.
pub const CLIENT_INDEX_MAX_ROWS: usize = 5_000;
pub const CLIENT_INDEX_MAX_BYTES: usize = 2 * 1024 * 1024;

/// Read only the client master, with strict bounds for the separate
/// contact-light name index. Unlike the full business snapshot, this query
/// does not open order, product or pricing tables.
pub fn read_client_index_rows(conn: &Connection) -> Result<Vec<Value>, String> {
    let mut stmt = conn.prepare(CORE_CLIENTS_SQL)
        .map_err(|_| "거래처 목록을 읽을 수 없습니다.".to_owned())?;
    let mut query = stmt.query([])
        .map_err(|_| "거래처 목록 조회에 실패했습니다.".to_owned())?;
    let mut clients = Vec::new();
    let mut bytes = 0usize;
    while let Some(row) = query.next()
        .map_err(|_| "거래처 목록 읽기에 실패했습니다.".to_owned())? {
        if clients.len() >= CLIENT_INDEX_MAX_ROWS {
            return Err("거래처 목록이 최대 5,000건을 초과했습니다.".into());
        }
        let raw: String = row.get(0)
            .map_err(|_| "거래처 자료가 손상됐습니다.".to_owned())?;
        bytes = bytes.checked_add(raw.len())
            .ok_or("거래처 목록 크기를 확인할 수 없습니다.")?;
        if bytes > CLIENT_INDEX_MAX_BYTES {
            return Err("거래처 목록이 최대 2MB를 초과했습니다.".into());
        }
        clients.push(serde_json::from_str::<Value>(&raw)
            .map_err(|_| "거래처 JSON 자료가 손상됐습니다.".to_owned())?);
    }
    Ok(clients)
}

/// The v3 physical root is deliberately not an object: older v2 projectors
/// cannot mistake a split ledger for an ordinary incomplete snapshot.
pub fn supported_relational_version(version:i64)->bool{matches!(version,2|3)}

pub(crate) fn decode_physical_envelope(conn:&Connection,raw:&str)->Result<Value,String>{
    let version=recovery::schema_version(conn)?;
    if version>3{return Err("이 프로그램보다 새로운 DB 구조입니다.".into());}
    let split=workflow_events::active(conn)?;
    if split!=(version==3){return Err("업무 이벤트 테이블과 DB 버전 불일치".into());}
    let mut stored:Value=serde_json::from_str(raw)
        .map_err(|_|"운영 업무 상태의 JSON 형식이 잘못되었습니다.".to_owned())?;
    if version==3{
        let items=stored.as_array_mut().ok_or("DB v3 저장 형식 불일치")?;
        if items.len()!=1 || !items[0].is_object(){return Err("DB v3 저장 형식 불일치".into());}
        return Ok(items.pop().expect("checked single element"));
    }
    Ok(stored)
}

pub(crate) fn encode_physical_envelope(conn:&Connection,state:&Value)->Result<String,String>{
    if !state.is_object(){return Err("업무 상태는 객체여야 합니다.".into());}
    let version=recovery::schema_version(conn)?;
    match version{
        0|1|2=>serde_json::to_string(state),
        3=>serde_json::to_string(&[state]),
        _=>return Err("지원하지 않는 DB 저장 형식입니다.".into()),
    }.map_err(|e|e.to_string())
}

fn read_envelope(conn: &Connection) -> Result<Value, String> {
    let raw: String = conn.query_row(
        "SELECT payload FROM app_state WHERE id=1",
        [],
        |row| row.get(0),
    ).map_err(|_| "운영 업무 상태를 읽지 못했습니다.".to_owned())?;
    let mut state=decode_physical_envelope(conn,&raw)?;
    workflow_events::hydrate(conn,&mut state)?;
    workflow_state::hydrate(conn,&mut state)?;
    Ok(state)
}

fn read_product_entities(conn:&Connection)->Result<Vec<Value>,String>{
    let mut products = read_entities(
        conn,
        "SELECT payload FROM core_products ORDER BY position,id",
    )?;
    let prices = read_children(
        conn,
        "SELECT product_id,payload FROM core_product_prices ORDER BY product_id",
    )?;
    attach(&mut products, "variants", prices)?;
    Ok(products)
}

fn read_catalog_entities(conn: &Connection) -> Result<(Vec<Value>, Vec<Value>), String> {
    Ok((read_product_entities(conn)?,read_entities(conn, CORE_CLIENTS_SQL)?))
}

/// Read the complete v2 business snapshot through the same relational
/// projector in every desktop host. The caller owns the SQLite connection,
/// snapshot consistency and schema-v2 verification; this function never writes.
pub fn read_v2_snapshot(conn: &Connection) -> Result<Value, String> {
    let mut state = read_envelope(conn)?;
    hydrate_v2(conn, &mut state)?;
    Ok(state)
}

/// Minimal v2 archive-recovery projection. The native operating gateway
/// currently admits schema v2 only. No orders' recipients, items, products,
/// event history or unrelated shipments are materialized in Rust.
pub fn read_v2_image_archive_projection(conn:&Connection,ids:&[&str])->Result<Value,String>{
    if recovery::schema_version(conn)?!=2{return Err("지원되지 않는 이미지 보관 DB 구조".into())}
    if workflow_state::active(conn)?{return Err("지원되지 않는 관계형 배송 상태입니다.".into())}
    let shipment_array:bool=conn.query_row(
        "SELECT json_type(payload,'$.workflow.shipments') IS 'array'
         AND json_type(payload,'$._workflowStateRelational') IS NULL FROM app_state WHERE id=1",
        [],|r|r.get(0)).map_err(|e|e.to_string())?;
    if !shipment_array{return Err("운영 배송 상태를 확인하지 못했습니다.".into())}
    let ids=serde_json::to_string(ids).map_err(|e|e.to_string())?;
    let orders=read_entities_with(conn,"SELECT payload FROM core_orders
        WHERE id IN (SELECT value FROM json_each(?1))",[&ids])?;
    let clients=read_entities_with(conn,"SELECT payload FROM core_clients WHERE id IN (
        SELECT client_id FROM core_orders WHERE id IN (SELECT value FROM json_each(?1)))",[&ids])?;
    let ships=read_entities_with(conn,"SELECT s.value FROM app_state a,
        json_each(a.payload,'$.workflow.shipments') s WHERE a.id=1
        AND json_extract(s.value,'$.orderId') IN (SELECT value FROM json_each(?1))",[&ids])?;
    let directory:Option<String>=conn.query_row(
        "SELECT json_extract(payload,'$.settings.excelDirectory') FROM app_state WHERE id=1",
        [],|r|r.get(0)).map_err(|e|e.to_string())?;
    Ok(serde_json::json!({"orders":orders,"clients":clients,"workflow":{"shipments":ships},
        "settings":{"excelDirectory":directory}}))
}

/// Read only product, price, client and envelope metadata for catalog screens.
/// Excludes order, recipient and item tables: those are never returned by the
/// egui load_catalog contract. The caller maintains one read transaction and
/// verifies the schema before calling this function.
pub fn read_v2_catalog_snapshot(conn: &Connection) -> Result<Value, String> {
    let mut state = read_envelope(conn)?;
    let (products, clients) = read_catalog_entities(conn)?;
    let root = state.as_object_mut()
        .ok_or("업무 상태는 객체여야 합니다.")?;
    root.insert("products".into(), Value::Array(products));
    root.insert("clients".into(), Value::Array(clients));
    // Never leak an older compatibility envelope's core orders to a catalog.
    root.remove("orders");
    Ok(state)
}

/// Stream order evidence, without reconstructing order/recipient/item JSON.
pub fn read_v2_recommendation_snapshot(conn:&Connection,client:&str)
    ->Result<recommendation_evidence::RecommendationSnapshot,String>{
    use recommendation_evidence::{RecommendationSnapshot,RecommendationEvidence,SaleAdmission,SaleOrderCounts,SelectionHistory};
    use std::collections::HashSet;
    let mut catalog=read_v2_catalog_snapshot(conn)?;
    let as_of=recommendation_evidence::today();
    let admitted=SaleAdmission::new(&catalog["workflow"]);
    let mut evidence=RecommendationEvidence::default();
    // Retain scalar order weights only, including zero-weight identities
    // for ownership validation. JSON payload remains the field authority.
    let mut weights=HashMap::<String,(u64,bool)>::new();
    let mut stmt=conn.prepare("SELECT id,
        CASE WHEN json_type(payload,'$.id')='text' THEN json_extract(payload,'$.id') END,
        CASE WHEN json_type(payload,'$.clientId')='text' THEN json_extract(payload,'$.clientId') END,
        CASE WHEN json_type(payload,'$.confirmedAt')='text' THEN json_extract(payload,'$.confirmedAt') END,
        CASE WHEN json_type(payload,'$.deletedAt')='text' THEN json_extract(payload,'$.deletedAt') END,
        CASE WHEN json_type(payload,'$.status')='text' THEN json_extract(payload,'$.status') END,
        CASE WHEN ?1<>'' AND json_type(payload,'$.clientId')='text'
            AND json_extract(payload,'$.clientId')=?1
            THEN payload -> '$.confirmationSnapshot' END
        FROM core_orders").map_err(|e|e.to_string())?;
    let mut rows=stmt.query([client]).map_err(|e|e.to_string())?;
    while let Some(row)=rows.next().map_err(|e|e.to_string())?{
        let id:String=row.get(0).map_err(|e|e.to_string())?;
        let text=|i:usize|row.get::<_,Option<String>>(i).map_err(|e|e.to_string());
        if id.is_empty()||text(1)?.as_deref()!=Some(id.as_str()){return Err("주문 소속 기록 불일치".into());}
        let owner=text(2)?.unwrap_or_default();
        let confirmed=text(3)?.unwrap_or_default();
        let deleted=text(4)?.unwrap_or_default();
        let status=text(5)?.unwrap_or_default();
        let weight=SaleOrderCounts::order_weight(&id,&deleted,&status,&confirmed,as_of);
        let own=!client.is_empty()&&owner==client;
        if SelectionHistory::accepts(&id,&deleted,&status,&confirmed,&owner,client){
            if let Some(raw)=text(6)?{
                let snapshot:Value=serde_json::from_str(&raw).map_err(|e|e.to_string())?;
                evidence.history.add_snapshot(&snapshot);
            }
        }
        weights.insert(id,(weight,own));
    }
    drop(rows);drop(stmt);
    let orphan:bool=conn.query_row("SELECT EXISTS(SELECT 1 FROM core_items i
        WHERE NOT EXISTS(SELECT 1 FROM core_recipients r WHERE r.id=i.recipient_id))",[],|r|r.get(0))
        .map_err(|e|e.to_string())?;
    if orphan{return Err("운영 업무자료에 소속되지 않은 하위 기록이 있습니다.".into());}
    // Ordered stream: one order's distinct products at a time, including
    // empty recipients for ownership validation.
    let mut stmt=conn.prepare("SELECT r.order_id,r.id,
        CASE WHEN json_type(r.payload,'$.id')='text' THEN json_extract(r.payload,'$.id') END,
        CASE WHEN json_type(i.payload,'$.productId')='text' THEN json_extract(i.payload,'$.productId') END
        FROM core_recipients r LEFT JOIN core_items i ON i.recipient_id=r.id
        ORDER BY r.order_id,r.id").map_err(|e|e.to_string())?;
    let mut rows=stmt.query([]).map_err(|e|e.to_string())?;
    let mut current=String::new();
    let mut seen_products=HashSet::<String>::new();
    while let Some(row)=rows.next().map_err(|e|e.to_string())?{
        let order:String=row.get(0).map_err(|e|e.to_string())?;
        let recipient:String=row.get(1).map_err(|e|e.to_string())?;
        let payload_id:Option<String>=row.get(2).map_err(|e|e.to_string())?;
        if recipient.is_empty()||payload_id.as_deref()!=Some(recipient.as_str()){
            return Err("수취인 소속 기록 불일치".into());
        }
        let &(w,own)=weights.get(&order).ok_or("운영 업무자료에 소속되지 않은 수취인이 있습니다.")?;
        if current!=order{current=order;seen_products.clear();}
        if w==0||!admitted.admits(&current,&recipient){continue;}
        let pid:Option<String>=row.get(3).map_err(|e|e.to_string())?;
        if let Some(pid)=pid.filter(|id|!id.is_empty()){
            if seen_products.insert(pid.clone()){evidence.sold.add_product(&pid,own,w);}
        }
    }
    drop(rows);drop(stmt);drop(admitted);drop(weights);
    catalog.as_object_mut().ok_or("업무 상태는 객체여야 합니다.")?.remove("workflow");
    Ok(RecommendationSnapshot{catalog,evidence,client_id:client.to_owned()})
}

/// Metadata-only read: settings and export records are owned by the
/// physical envelope, not the relational order or workflow ledger tables.
/// The caller must hold the same consistent read transaction as full reads.
fn read_metadata_fields(conn:&Connection,fields:&[&str])->Result<Value,String>{
    let raw:String=conn.query_row("SELECT payload FROM app_state WHERE id=1",[],
        |row|row.get(0)).map_err(|e|e.to_string())?;
    let mut envelope=decode_physical_envelope(conn,&raw)?;
    let root=envelope.as_object_mut().ok_or("업무 상태는 객체여야 합니다.")?;
    let mut projected=serde_json::Map::new();
    for key in fields{
        if let Some(value)=root.remove(*key){projected.insert((*key).to_owned(),value);}
    }
    Ok(Value::Object(projected))
}

/// Startup directory admission needs no client master or workflow hydration.
pub fn read_v2_settings_metadata(conn:&Connection)->Result<Value,String>{
    read_metadata_fields(conn,&["revision","settings"])
}

/// Product maintenance uses the same authoritative product/variant
/// projector as the catalog, without unrelated clients or workflow history.
pub fn read_v2_product_maintenance_snapshot(conn:&Connection)->Result<Value,String>{
    let mut state=read_metadata_fields(conn,&["revision"])?;
    state["products"]=Value::Array(read_product_entities(conn)?);
    Ok(state)
}

/// Settings needs the current client account references but no product,
/// order, recipient, item or historical workflow rows.
pub fn read_v2_settings_snapshot(conn:&Connection)->Result<Value,String>{
    let mut state=read_v2_settings_metadata(conn)?;
    state["clients"]=Value::Array(read_entities(conn,CORE_CLIENTS_SQL)?);
    Ok(state)
}

/// Recorded export file/folder opening does not require order hydration.
pub fn read_v2_export_metadata(conn:&Connection)->Result<Value,String>{
    read_metadata_fields(conn,&["revision","settings","exports"])
}

#[cfg(test)]
mod metadata_snapshot_cost_tests{
    use super::*;
    use serde_json::json;

    #[test]
    fn settings_and_export_reads_do_not_require_unrelated_relational_tables(){
        let conn=Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE core_schema(key TEXT,version INTEGER);
            INSERT INTO core_schema VALUES ('business-core',2);
            CREATE TABLE app_state(id INTEGER PRIMARY KEY,payload TEXT);
            CREATE TABLE core_clients(id TEXT PRIMARY KEY,position INTEGER,payload TEXT);").unwrap();
        let root=json!({"revision":7,"settings":{"excelDirectory":"synthetic","accounts":[]},
            "exports":[{"id":"x","filename":"test.xlsx"}],
            "orders":[{"id":"legacy"}],"workflow":{"events":[{"id":"e"}]}});
        let client=json!({"id":"c","accountId":"a"});
        conn.execute("INSERT INTO app_state VALUES (1,?1)",[root.to_string()]).unwrap();
        conn.execute("INSERT INTO core_clients VALUES ('c',0,?1)",[client.to_string()]).unwrap();
        assert_eq!(read_v2_settings_snapshot(&conn).unwrap(),
            json!({"revision":7,"settings":root["settings"],"clients":[client]}));
        conn.execute("DROP TABLE core_clients",[]).unwrap();
        assert_eq!(read_v2_export_metadata(&conn).unwrap(),
            json!({"revision":7,"settings":root["settings"],"exports":root["exports"]}));
        assert!(read_v2_settings_snapshot(&conn).is_err());
        assert_eq!(read_v2_settings_metadata(&conn).unwrap(),
            json!({"revision":7,"settings":root["settings"]}));
        // The product-only startup reader shares the actual variant projector
        // and does not need client, order or workflow tables.
        conn.execute_batch("CREATE TABLE core_products(id TEXT PRIMARY KEY,position INTEGER,payload TEXT);
            CREATE TABLE core_product_prices(product_id TEXT,payload TEXT);").unwrap();
        let product=json!({"id":"p","defaultColor":"색상 미표기"});
        let variant=json!({"id":"v","color":"색상 미표기","retail":1000});
        conn.execute("INSERT INTO core_products VALUES('p',0,?1)",[product.to_string()]).unwrap();
        conn.execute("INSERT INTO core_product_prices VALUES('p',?1)",[variant.to_string()]).unwrap();
        let mut actual=read_v2_product_maintenance_snapshot(&conn).unwrap();
        assert_eq!(actual,json!({"revision":7,"products":[{"id":"p",
            "defaultColor":"색상 미표기","variants":[variant]}]}));
        assert_eq!(product_colors::normalize_catalog_attributes(&mut actual).unwrap(),2);
        assert_eq!(product_colors::normalize_catalog_attributes(&mut actual).unwrap(),0);
    }

    #[test]
    fn image_archive_projection_reads_only_requested_orders_and_shipments(){
        let conn=Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE core_schema(key TEXT,version INTEGER);
            INSERT INTO core_schema VALUES('business-core',2);
            CREATE TABLE app_state(id INTEGER PRIMARY KEY,payload TEXT);
            CREATE TABLE core_orders(id TEXT PRIMARY KEY,client_id TEXT,payload TEXT);
            CREATE TABLE core_clients(id TEXT PRIMARY KEY,payload TEXT);").unwrap();
        let paid=json!({"id":"s1","orderId":"o1","step":4});
        let root=json!({"revision":7,"settings":{"excelDirectory":"synthetic-archive"},"workflow":{"shipments":[paid,
            {"id":"s2","orderId":"o2","step":1}],"events":[{"id":"unrelated"}]}});
        conn.execute("INSERT INTO app_state VALUES(1,?1)",[root.to_string()]).unwrap();
        let order=json!({"id":"o1","clientId":"c1"});
        let client=json!({"id":"c1","name":"합성 거래처"});
        conn.execute("INSERT INTO core_orders VALUES('o1','c1',?1)",[order.to_string()]).unwrap();
        conn.execute("INSERT INTO core_orders VALUES('o2','c2','{}')",[]).unwrap();
        conn.execute("INSERT INTO core_clients VALUES('c1',?1)",[client.to_string()]).unwrap();
        conn.execute("INSERT INTO core_clients VALUES('c2','{}')",[]).unwrap();
        assert_eq!(read_v2_image_archive_projection(&conn,&["o1"]).unwrap(),
            json!({"orders":[order],"clients":[client],"workflow":{"shipments":[root["workflow"]["shipments"][0]]},
                "settings":{"excelDirectory":"synthetic-archive"}}));
        assert_eq!(read_v2_image_archive_projection(&conn,&[]).unwrap(),
            json!({"orders":[],"clients":[],"workflow":{"shipments":[]},"settings":{"excelDirectory":"synthetic-archive"}}));
        conn.execute("UPDATE app_state SET payload=json_remove(payload,'$.workflow.shipments') WHERE id=1",[]).unwrap();
        assert!(read_v2_image_archive_projection(&conn,&["o1"]).is_err());
    }

    #[test]
    fn conditional_update_noop_preserves_revision_and_executes_no_dml(){
        let mut conn=Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE core_schema(key TEXT,version INTEGER);
            INSERT INTO core_schema VALUES ('business-core',2);
            CREATE TABLE app_state(id INTEGER PRIMARY KEY,payload TEXT);
            CREATE TABLE core_products(id TEXT PRIMARY KEY,position INTEGER,payload TEXT);
            CREATE TABLE core_product_prices(product_id TEXT,payload TEXT);
            CREATE TABLE core_clients(id TEXT PRIMARY KEY,position INTEGER,payload TEXT);
            CREATE TABLE core_orders(id TEXT PRIMARY KEY,position INTEGER,payload TEXT);
            CREATE TABLE core_recipients(id TEXT PRIMARY KEY,order_id TEXT,position INTEGER,payload TEXT);
            CREATE TABLE core_items(id TEXT PRIMARY KEY,recipient_id TEXT,position INTEGER,payload TEXT);").unwrap();
        let root=json!({"revision":7,"settings":{},"workflow":{"shipments":[]}});
        conn.execute("INSERT INTO app_state VALUES (1,?1)",[root.to_string()]).unwrap();
        let before=read_v2_snapshot(&conn).unwrap();
        let count:i64=conn.query_row("SELECT total_changes()",[],|row|row.get(0)).unwrap();
        let result=update_v2_snapshot_if_changed(&mut conn,7,true,|current|{
            assert_eq!(current,&before);
            Ok(None)
        }).unwrap();
        assert_eq!(result,before);
        assert_eq!(conn.query_row("SELECT total_changes()",[],|row|row.get::<_,i64>(0)).unwrap(),count);
        assert!(update_v2_snapshot_if_changed(&mut conn,6,true,|_|{
            panic!("stale revision must not run the no-op reducer")
        }).is_err());
        assert_eq!(read_v2_snapshot(&conn).unwrap(),before);
    }
}

// Full, single-order and complementary projections share ownership checks.
fn read_order_entities(conn:&Connection,only:Option<&str>)->Result<Vec<Value>,String>{
    read_order_partition(conn,only,false)
}

fn read_order_partition(conn:&Connection,only:Option<&str>,exclude:bool)
    ->Result<Vec<Value>,String>{
    let (orders,recipients,items,owner_sql)=if exclude{
        let id=only.ok_or("제외할 주문 ID 누락")?;
        (
            read_entities_with(conn,"SELECT payload FROM core_orders WHERE id<>?1 ORDER BY position,id",[id])?,
            read_entities_with(conn,"SELECT payload FROM core_recipients WHERE order_id<>?1 ORDER BY position,id",[id])?,
            read_children_with(conn,"SELECT recipient_id,payload FROM core_items
                WHERE recipient_id NOT IN (SELECT id FROM core_recipients WHERE order_id=?1)
                ORDER BY recipient_id,position,id",[id])?,
            "SELECT order_id,id FROM core_recipients WHERE order_id<>?1 ORDER BY order_id,position,id"
        )
    }else if let Some(id)=only{
        (
            read_entities_with(conn,"SELECT payload FROM core_orders WHERE id=?1 ORDER BY position,id",[id])?,
            read_entities_with(conn,"SELECT payload FROM core_recipients WHERE order_id=?1 ORDER BY position,id",[id])?,
            read_children_with(conn,"SELECT recipient_id,payload FROM core_items
                WHERE recipient_id IN (SELECT id FROM core_recipients WHERE order_id=?1)
                ORDER BY recipient_id,position,id",[id])?,
            "SELECT order_id,id FROM core_recipients WHERE order_id=?1 ORDER BY order_id,position,id"
        )
    }else{
        (
            read_entities(conn,"SELECT payload FROM core_orders ORDER BY position,id")?,
            read_entities(conn,"SELECT payload FROM core_recipients ORDER BY position,id")?,
            read_children(conn,"SELECT recipient_id,payload FROM core_items ORDER BY recipient_id,position,id")?,
            "SELECT order_id,id FROM core_recipients ORDER BY order_id,position,id"
        )
    };
    attach_order_children(conn,orders,recipients,items,owner_sql,rusqlite::params_from_iter(only))
}

/// Multi-order partition for factory replies. A single JSON-array parameter
/// avoids SQL variable limits and uses the same child ownership checks.
fn read_factory_order_partition(conn:&Connection,ids:&[String],exclude:bool)
    ->Result<Vec<Value>,String>{
    let ids=serde_json::to_string(ids).map_err(|e|e.to_string())?;
    let op=if exclude{"NOT IN"}else{"IN"};
    let orders_sql=format!("SELECT payload FROM core_orders WHERE id {op} (SELECT value FROM json_each(?1)) ORDER BY position,id");
    let recipients_sql=format!("SELECT payload FROM core_recipients WHERE order_id {op} (SELECT value FROM json_each(?1)) ORDER BY position,id");
    let items_sql=format!("SELECT recipient_id,payload FROM core_items WHERE recipient_id IN (SELECT id FROM core_recipients WHERE order_id {op} (SELECT value FROM json_each(?1))) ORDER BY recipient_id,position,id");
    let owner_sql=format!("SELECT order_id,id FROM core_recipients WHERE order_id {op} (SELECT value FROM json_each(?1)) ORDER BY order_id,position,id");
    let orders=read_entities_with(conn,&orders_sql,[&ids])?;
    let recipients=read_entities_with(conn,&recipients_sql,[&ids])?;
    let items=read_children_with(conn,&items_sql,[&ids])?;
    attach_order_children(conn,orders,recipients,items,&owner_sql,[&ids])
}
fn attach_order_children(conn:&Connection,mut orders:Vec<Value>,mut recipients:Vec<Value>,
    items:HashMap<String,Vec<Value>>,owner_sql:&str,params:impl rusqlite::Params)
    ->Result<Vec<Value>,String>{
    attach(&mut recipients, "items", items)?;
    let mut stmt=conn.prepare(owner_sql).map_err(|_|"수취인 소속 조회 준비 실패".to_owned())?;
    let owners=stmt.query_map(params,|row|{
        Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?))
    }).map_err(|_| "수취인 소속 조회 실패".to_owned())?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|_| "수취인 소속 결과 오류".to_owned())?;
    drop(stmt);

    let mut by_id: HashMap<String, Value> = HashMap::new();
    for recipient in recipients {
        let id = recipient.get("id").and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .ok_or("수취인 ID 누락")?.to_owned();
        if by_id.insert(id, recipient).is_some() {
            return Err("중복 수취인 ID가 있습니다.".into());
        }
    }

    let mut grouped: HashMap<String, Vec<Value>> = HashMap::new();
    for (order_id, recipient_id) in owners {
        let recipient = by_id.remove(&recipient_id)
            .ok_or("수취인 소속 기록 불일치")?;
        grouped.entry(order_id).or_default().push(recipient);
    }
    if !by_id.is_empty() {
        return Err("연결되지 않은 수취인 기록이 있습니다.".into());
    }
    attach(&mut orders, "recipients", grouped)?;
    Ok(orders)
}

/// Hydrate a schema-v2 snapshot within a consistent transaction.
pub fn hydrate_v2(conn: &Connection, state: &mut Value) -> Result<(), String> {
    let (products,clients)=read_catalog_entities(conn)?;
    let orders=read_order_entities(conn,None)?;
    let root = state.as_object_mut()
        .ok_or("업무 상태는 객체여야 합니다.")?;
    root.insert("products".into(), Value::Array(products));
    root.insert("clients".into(), Value::Array(clients));
    root.insert("orders".into(), Value::Array(orders));
    Ok(())
}

pub use settings_commands::{dispatch_location_usage,validate_dispatch_location_transition,transfer_dispatch_v2,
    DISPATCH_FULFILLMENT_METHODS,validate_dispatch_fulfillment,dispatch_supports_fulfillment};

pub use settings_commands::{business_registration_key,business_registration_error,business_profile_usage,validate_business_profile_transition,
    business_profile_usage_with_working_refs,validate_business_profile_transition_with_working_refs,
    business_lookup_number,business_lookup_input_error,business_number_classification,business_date,business_corporation_number,
    business_verification_request,business_verification_binding,business_identity_format_error,
    business_status_valid,business_status_response_valid,business_verification_valid,business_verification_current,business_official_error};

pub use settings_commands::{sales_channel_platform_key,sales_channel_error,sales_channel_usage,validate_sales_channel_transition,validate_channel_policy_refs,channel_dispatch_reference_count,
    sales_channel_usage_with_working_refs,validate_sales_channel_transition_with_working_refs};
