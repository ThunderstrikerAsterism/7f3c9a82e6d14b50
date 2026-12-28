//! Transport boundary for the egui UI.
//!
//! Views and reception services depend on BandoGateway only. They must not
//! import native Rust modules, reqwest, Tauri, or a database connection.
//! Local and future HTTPS adapters preserve the same JSON business contract.
//!
//! Business queries use a read-only allowlist. Explicit writes use separate
//! native v2 commands behind existing-database authorization, revision CAS
//! and Rust rules validation. The isolated reception workspace never
//! confirms an operating order. No HTTP->local fallback.

use serde_json::Value;
use std::sync::Arc;
use crate::preview_store::{PreviewStore, WorkingSource};
// Keep the VAT preview on the production rules export in test and app builds.
pub(crate) use bando_data_access::native_rules::reception_managed_vat_preview_line;

// Production uses the existing shared compiled engine. Retain the embedded
// unit-test module paths (including their test-only instrumentation).
#[cfg(not(test))]
use bando_data_access::native_recognition as recognition;
#[cfg(test)]
#[path = "../../crates/bando-data-access/src/business_core/recognition/mod.rs"]
mod recognition;
pub(crate) use recognition::{compare_approval_observations,fit_snapshot_client_id,BoundFitReview,StoredTypePolicy,valid_used_order_evidence,verify_used_order_evidence,verify_used_order_evidence_many};
#[cfg(test)]
pub(crate) use recognition::{requested_observation_proof_for_test,approval_replay_counts_for_test,analyze_order_with_stored_profiles};
#[cfg(test)]
pub(crate) use recognition::{fit_confirmed_profiles_review,fit_confirmed_profiles_bound};
#[cfg(test)]
pub(crate) fn summarize_learning_for_test(order:&Value)->Result<Value,String>{
    recognition::execute("summarize_learning_confirmation",order.clone())
}
#[cfg(test)]
pub(crate) fn analyze_learning_for_test(raw:&str,state:&Value)->Result<Value,String>{
    recognition::execute("analyze_order",serde_json::json!({"raw":raw,"state":state,"includeCatalogInputDigest":true}))
}
#[cfg(test)]
pub(crate) fn fit_learning_for_test(request:&Value,read:impl FnOnce(&[&Value],&Value)
    ->Result<std::collections::BTreeMap<String,Value>,String>)->Result<Value,String>{
    recognition::fit_confirmed_profiles(request,read)
}
#[cfg(not(test))]
pub(crate) use bando_data_access::native_rules as rules;
#[cfg(test)]
#[path = "../../crates/bando-data-access/src/business_core/rules/mod.rs"]
pub(crate) mod rules;
#[path = "../../crates/bando-data-access/src/business_core/output/mod.rs"]
pub(crate) mod output;
pub(crate) use output::{format_automatic_greeting_for_display,resolve_automatic_greeting};
#[path = "../../crates/bando-data-access/src/business_core/catalog_clients/title_clients.rs"]
mod native_title_clients;

#[derive(Clone, Copy, Debug)]
pub enum ReadOperation {
    AnalyzeOrder,
    ResolveRetailUnitPrice,
    ResolveRemoteDeliveryArea,
    AutoMatchReceptionClient,
    ReceptionClientCandidates,
    ClientCandidates,
    NewReception,
    MergeReceptionAnalysis,
    ChangeOrderClient,
    CalculateReceptionQuote,
    ManualClassification,
    SearchProductsWithUrls,
    ManagementProducts,
    ReviewProductRecommendations,
    PreviewWorkflow,
    PreviewOrder,
    OrderIssuesWithActions,
    ApplyIssueAction,
    ReadShipments,
    ListOrderHistoryView,
    ListOrderHistory,
    PrepareSettlement,
    ShippingManagerView,
    ProductFreightView,
    DefaultProductRule,
    RenderAutomaticMessage,
    RenderAutomaticRequest,
    DecorateAutomaticCopy,
    ValidateAutomaticTemplates,
    ValidateProvisionalProductNotices,
}

impl ReadOperation {
    pub fn domain(self) -> &'static str {
        match self {
            Self::AnalyzeOrder => "recognition",
            Self::ResolveRetailUnitPrice
            | Self::ResolveRemoteDeliveryArea
            | Self::ValidateAutomaticTemplates | Self::ValidateProvisionalProductNotices => "rules",
            Self::AutoMatchReceptionClient | Self::ReceptionClientCandidates
            | Self::ClientCandidates | Self::SearchProductsWithUrls
            | Self::ManagementProducts | Self::ReviewProductRecommendations => "catalog_clients",
            Self::NewReception | Self::MergeReceptionAnalysis
            | Self::ChangeOrderClient
            | Self::CalculateReceptionQuote | Self::ManualClassification
            | Self::PreviewWorkflow | Self::PreviewOrder
            | Self::OrderIssuesWithActions | Self::ApplyIssueAction
            | Self::ReadShipments | Self::ListOrderHistoryView | Self::ListOrderHistory
            | Self::ShippingManagerView
            | Self::ProductFreightView | Self::DefaultProductRule => "rules",
            Self::RenderAutomaticMessage | Self::RenderAutomaticRequest | Self::DecorateAutomaticCopy
            | Self::PrepareSettlement => "output",
        }
    }

    pub fn operation(self) -> &'static str {
        match self {
            Self::AnalyzeOrder => "analyze_order",
            Self::ResolveRetailUnitPrice => "resolve_unit_price",
            Self::ResolveRemoteDeliveryArea => "resolve_remote_delivery_area",
            Self::AutoMatchReceptionClient => "auto_match_reception_client",
            Self::ReceptionClientCandidates => "reception_client_candidates",
            Self::ClientCandidates => "client_candidates",
            Self::NewReception => "apply_reception_action",
            Self::MergeReceptionAnalysis => "merge_reception_analysis",
            Self::ChangeOrderClient => "order_edit_rules",
            Self::CalculateReceptionQuote => "calculate_reception_quote",
            Self::ManualClassification => "apply_manual_classification",
            Self::SearchProductsWithUrls => "search_products_with_urls",
            Self::ManagementProducts => "management_products",
            Self::ReviewProductRecommendations => "review_product_recommendations",
            Self::PreviewWorkflow => "preview_workflow",
            Self::PreviewOrder => "preview_order",
            Self::OrderIssuesWithActions => "order_issues_with_actions",
            Self::ApplyIssueAction => "apply_issue_action",
            Self::ReadShipments => "read_shipments",
            Self::ListOrderHistoryView => "list_order_history_view",
            Self::ListOrderHistory => "list_order_history",
            Self::PrepareSettlement => "prepare_settlement",
            Self::ShippingManagerView => "shipping_manager_view",
            Self::ProductFreightView => "apply_shipping_action",
            Self::DefaultProductRule => "apply_shipping_action",
            Self::RenderAutomaticMessage => "render_automatic_message",
            Self::RenderAutomaticRequest => "render_automatic_request",
            Self::DecorateAutomaticCopy => "decorate_automatic_copy",
            Self::ValidateAutomaticTemplates => "validate_automatic_templates",
            Self::ValidateProvisionalProductNotices => "validate_provisional_product_notices",
        }
    }
}

/// Lightweight reception metadata; no order or product projection.
pub struct ReceptionMetadata {
    pub inbox:Result<Option<String>,String>,
    pub clients:Result<Vec<Value>,String>,
    pub dispatch_locations:Option<Value>,
    pub business_directory:Value,
    pub price_tiers:Value,
}
pub(crate) fn directory_metadata(settings:&Value)->Value{
    let project=|key:&str|settings[key].as_array().into_iter().flatten()
        .map(|row|{
            let mut result=serde_json::json!({"id":row["id"],"name":row["name"],"active":row["active"],
                "businessId":row["businessId"],"defaultDispatchLocationId":row["defaultDispatchLocationId"],
                "platform":row["platform"]});
            // Intake reads the actual policy and provenance. Absence is
            // significant: a null legacy marker/sender is not a valid ID.
            let keys:&[&str]=if key=="salesChannels"{
                &["policy","showInReception","legacyIntakeRoute","senderId","dispatchLocationIds","intakeSources","registrationMethods"]
            }else{&["legacyCatalogKey"]};
            for &field in keys{if let Some(value)=row.get(field){result[field]=value.clone();}}
            result
        }).collect::<Vec<_>>();
    serde_json::json!({"businessProfiles":project("businessProfiles"),"salesChannels":project("salesChannels"),
        "defaultBusinessId":settings["defaultBusinessId"],"legacySalesRoutesMigrated":settings["legacySalesRoutesMigrated"]})
}
fn inbox_path(settings:&Value)->Option<String>{
    settings.get("orderImageInboxDirectory").and_then(Value::as_str)
        .map(str::trim).filter(|path|!path.is_empty()).map(str::to_owned)
}

pub trait BandoGateway: Send + Sync {
    /// A minimal catalog snapshot (products, aliases, brands), plus an
    /// explicitly configured name-only client index. No operational database,
    /// confirmed orders, customer contacts or workflow state.
    /// This method does not persist or mutate anything.
    fn load_catalog(&self) -> Result<Value, String>;
    fn load_product_catalog(&self)->Result<Value,String>{self.load_catalog()}
    fn load_reception_catalog(&self)->Result<Value,String>{self.load_catalog()}
    fn load_reception_review_catalog(&self,_client_id:Option<&str>)->Result<Value,String>{self.load_catalog()}
    /// Client management uses only the authoritative Tauri v2 business DB.
    /// Upsert/archive requires explicit write authorization; no egui shadow DB.
    fn load_client_master(&self) -> Result<Value, String> {
        Err("거래처 관리 조회를 지원하지 않는 연결입니다.".into())
    }
    fn mutate_client_master(&self,_expected:Value,_action:&str,_client:Value)
        -> Result<Value,String> {
        Err("이 연결은 거래처 변경 저장을 지원하지 않습니다.".into())
    }
    fn archive_client_workbook(&self)->Result<String,String>{Err("거래처 Excel 미지원 연결".into())}
    #[cfg(windows)]
    fn preview_client_workbook(&self,_source:Value)->Result<Value,String>{Err("거래처 Excel 미지원 연결".into())}
    #[cfg(windows)]
    fn preview_client_address_reconciliation(&self)->Result<Value,String>{Err("거래처 주소 정리 미지원 연결".into())}
    fn apply_client_workbook(&self,_review:Value)->Result<Value,String>{Err("거래처 Excel 미지원 연결".into())}
    /// Native settings are separate from the order editor. The local adapter
    /// either persists in the isolated egui DB or explicitly delegates to
    /// Tauri's existing settings_patch transaction. HTTP is never fallback.
    fn load_settings(&self)->Result<Value,String>{
        Err("이 연결은 설정 조회를 지원하지 않습니다.".into())
    }
    fn patch_settings(&self,_changes:Value,_expected:Value)->Result<Value,String>{
        Err("이 연결은 설정 저장을 지원하지 않습니다.".into())
    }
    fn preview_account_transfer(&self,_revision:u64,_source:&str)->Result<Value,String>{Err("계좌 이전 미지원 연결".into())}
    fn transfer_account(&self,_request:Value)->Result<Value,String>{Err("계좌 이전 미지원 연결".into())}
    fn dispatch_location_usage(&self,_revision:u64)->Result<Value,String>{Err("출고지 조회 미지원 연결".into())}
    fn transfer_dispatch(&self,_request:Value)->Result<Value,String>{Err("출고지 이전 미지원 연결".into())}
    fn model_group_write_enabled(&self)->bool {false}
    fn patch_model_groups(&self,_groups:Value,_expected:Value)->Result<Value,String>{
        Err("이 연결에서는 모델군 저장을 지원하지 않습니다.".into())
    }
    fn settings_data(&self,_operation:&str,_filename:Option<&str>)->Result<Value,String>{
        Err("이 연결은 업무 감사 기록과 백업을 지원하지 않습니다.".into())
    }
    /// Opt-in native freight write through the shared Rust v2 transaction.
    /// Does not spawn Tauri or write to the isolated egui preview DB.
    fn mutate_excel_workflow(
        &self,_revision:u64,_action:&str,_shipment_id:&str,
        _queue_id:&str,_origin:&str,_value:Value,
    )->Result<Value,String>{
        Err("이 연결에서는 Excel 관리 작업 저장을 지원하지 않습니다.".into())
    }
    fn excel_write_enabled(&self)->bool{false}
    fn export_excel(&self,_origin:&str,_ids:&[String])->Result<Value,String>{
        Err("이 연결에서는 Excel 파일 생성 및 출력 이력 저장을 지원하지 않습니다.".into())
    }
    fn open_excel_file(&self,_id:&str)->Result<(),String>{
        Err("이 연결에서는 Excel 파일 열기를 지원하지 않습니다.".into())
    }
    fn open_excel_folder(&self,_id:Option<&str>,_origin:Option<&str>)->Result<(),String>{
        Err("이 연결에서는 Excel 폴더 열기를 지원하지 않습니다.".into())
    }
    fn shipping_write_enabled(&self) -> bool { false }
    fn mutate_shipping(&self,_revision:u64,_action:&str,_data:Value)
        -> Result<Value,String> {
        Err("이 연결에서는 운영 운임 변경을 지원하지 않습니다.".into())
    }
    /// All product-management writes call the shared native Rust service.
    /// A read-only index or the egui preview catalog is never a fallback.
    fn product_write_enabled(&self)->bool {false}
    fn mutate_product(&self,_revision:u64,_action:&str,_data:Value)
        -> Result<Value,String>{
        Err("이 연결에서는 운영 상품 변경을 지원하지 않습니다.".into())
    }
    /// Export product workbook to the configured, dated Excel archive.
    /// Download is read-only with respect to the business DB.
    fn archive_product_workbook(&self)->Result<String,String>{
        Err("이 연결에서는 상품 Excel 보관함 저장을 지원하지 않습니다.".into())
    }
    fn open_product_export_folder(&self,_path:&std::path::Path)->Result<(),String>{
        Err("이 연결에서는 상품 Excel 폴더 열기를 지원하지 않습니다.".into())
    }
    /// Preview the parsed product workbook using the original native catalog engine.
    #[cfg(windows)]
    fn preview_product_workbook(&self,_source:Value)->Result<Value,String>{
        Err("상품 Excel 변경 검토를 지원하지 않는 연결입니다.".into())
    }
    /// Apply a reviewed workbook only after manual backup and native revision CAS.
    fn apply_product_workbook(&self,_preview:Value)->Result<Value,String>{
        Err("상품 Excel 변경 저장을 지원하지 않는 연결입니다.".into())
    }
    /// Full v2 business snapshot for native rules only, from an explicitly
    /// configured read-only operational DB. This must never mutate SQLite.
    fn load_business_state(&self) -> Result<Value, String> {
        Err("서버에는 주문 수정 미리보기 계약이 아직 없습니다.".into())
    }
    /// Default adapter keeps the existing JSON query contract.
    fn review_product_recommendations(&self,client:&str,requests:Vec<Value>)->Result<Value,String>{
        let state=if self.isolated_client_identity_link(){self.load_catalog()?}
            else{self.load_business_state()?};
        self.execute(ReadOperation::ReviewProductRecommendations,
            serde_json::json!({"state":state,"clientId":client,"requests":requests}))
    }
    /// Explicit client ID selection may be persisted in the isolated egui
    /// receipt when no business DB is configured; it is NOT native pricing,
    /// freight, order commit or an alternative to the Tauri writer.
    fn isolated_client_identity_link(&self) -> bool { false }
    /// An operating working reception requires an existing, authorized v2
    /// business SQLite file and explicit write opt-in. The native Rust
    /// transaction never confirms an order or writes to a preview fallback.
    #[cfg(test)]
    fn working_commit_enabled(&self) -> bool { false }
    #[cfg(test)]
    fn commit_working_reception(&self, _request: Value) -> Result<Value,String> {
        Err("운영 미확정 접수 저장 연결이 설정되지 않았습니다.".into())
    }
    /// Group progression, undo, delete/restore and shipment grouping all
    /// use the original native Rust rule reducers and the v2 revision CAS.
    /// Never mutate the read-only egui preview store or an HTTP fallback.
    fn workflow_write_enabled(&self)->bool{false}
    /// Adapters without a native revision probe refresh only on entry.
    fn reception_metadata(&self,_known:Option<u64>)
        ->Result<(Option<u64>,Option<ReceptionMetadata>),String>{
        let saved=self.load_settings();
        let dispatch_locations=saved.as_ref().ok().map(|v|v["settings"]["dispatchLocations"].clone());
        let business_directory=saved.as_ref().ok().map(|v|directory_metadata(&v["settings"])).unwrap_or(Value::Null);
        let price_tiers=saved.as_ref().ok().map(|v|v["settings"]["priceTiers"].clone()).unwrap_or(Value::Null);
        let inbox=saved.and_then(|v|{
            let settings=v.get("settings").filter(|v|v.is_object())
                .ok_or("저장된 폴더 설정 형식 오류")?;
            Ok(inbox_path(settings))
        });
        let clients=self.load_catalog().and_then(|v|v.get("clients")
            .and_then(Value::as_array).cloned().ok_or("거래처 목록 형식 오류".into()));
        Ok((None,Some(ReceptionMetadata{inbox,clients,dispatch_locations,business_directory,price_tiers})))
    }
    /// Native shipment mutations support order-scoped projection when the commit proves its scope.
    fn supports_scoped_freight_refresh(&self)->bool{false}
    /// Prepare an owned read-only board snapshot with native pending freight.
    /// Adapters without an operational local snapshot retain their own projection.
    fn prepare_workflow_preview(&self,_state:&mut Value)->Result<(),String>{Ok(())}
    fn mutate_workflow(
        &self,_expected_revision:u64,_action:&str,_args:Value
    )->Result<Value,String>{
        Err("현재 연결은 주문 묶음 업무 변경을 지원하지 않습니다.".into())
    }
    /// A per-shipment employee management memo is writable only through
    /// the existing authorized operational shipment DB boundary.
    fn shipment_memo_write_enabled(&self)->bool{false}
    fn save_quick_driver_phone(&self,_revision:u64,_shipment_id:&str,_phone:&str)->Result<Value,String>{
        Err("이 연결에서는 기사 전화번호 저장을 지원하지 않습니다.".into())
    }
    fn save_shipment_management_memo(
        &self,_revision:u64,_shipment_id:&str,_memo:&str
    )->Result<Value,String>{
        Err("이 연결에서는 발송 건 관리 메모 저장을 지원하지 않습니다.".into())
    }
    /// The currently open, unconfirmed source in a separate storage domain.
    /// This never creates a confirmed business order.
    fn load_working_source(&self) -> Result<WorkingSource, String>;
    /// Conditional write: another process may not overwrite a newer source.
    fn save_working_source(&self, source: &WorkingSource) -> Result<u64, String>;
    fn save_working_source_with_images(&self,source:&WorkingSource,_deleted:Option<&str>,
        images:&[(String,crate::folder_image_inbox::Candidate)])->Result<u64,String>{
        if !images.is_empty(){return Err("이 연결에서는 발주 이미지 작업 기록을 저장할 수 없습니다.".into())}
        self.save_working_source(source)
    }
    /// Edit-only native preview. HTTP and test adapters retain the full quote.
    fn calculate_reception_edit_quote(&self,payload:Value)->Result<Value,String>{
        self.execute(ReadOperation::CalculateReceptionQuote,payload)
    }
    /// Display only; copy authorization must use execute directly.
    fn render_automatic_preview(&self,payload:Value)->Result<Value,String>{
        self.execute(ReadOperation::RenderAutomaticMessage,payload)
    }
    /// Execute one of the explicitly allowed read-only business operations.
    fn execute(&self, operation: ReadOperation, payload: Value) -> Result<Value, String>;
    // Local callers reuse first-analysis directory observations; default
    // adapters preserve the existing remote AnalyzeOrder contract.
    fn analyze_reception_order(&self,payload:Value,_frozen_address_evidence:Option<&Value>)->Result<Value,String>{
        let mut result=self.execute(ReadOperation::AnalyzeOrder,payload)?;
        // The default (including remote) adapter cannot authorize the
        // native-only dependent-address enrichment path.
        if let Some(output)=result.as_object_mut(){output.remove("localAddressEnrichment");}
        Ok(result)
    }
}

pub(crate) fn kakao_title_key(title:&str)->String{native_title_clients::key(title)}
#[cfg(test)]
pub(crate) fn learning_catalog_for_test(full:&Value)->Result<Value,String>{
    management_catalog_projection(full)
}
fn management_catalog_projection(full:&Value)->Result<Value,String>{
    let (clients,mut settings)=crate::client_directory::project_index(full)?;
    settings["colorGuidanceGroups"]=full["settings"]
        .get("colorGuidanceGroups").cloned().unwrap_or(Value::Null);
    settings["dispatchLocations"]=full["settings"]["dispatchLocations"].clone();
    Ok(serde_json::json!({
        "revision":full.get("revision"),"products":full.get("products"),
        "aliases":full.get("aliases"),"brands":full.get("brands"),
        "categories":full.get("categories"),"shipping":full.get("shipping"),
        "clients":clients,"settings":settings
    }))
}


// Keep the old management projection for historical catalog digests.
fn reception_catalog_projection(full:&Value)->Result<Value,String>{
    let mut catalog=management_catalog_projection(full)?;
    let directory=directory_metadata(&full["settings"]);
    catalog["settings"]["businessProfiles"]=directory["businessProfiles"].clone();
    catalog["settings"]["salesChannels"]=directory["salesChannels"].clone();
    Ok(catalog)
}
// Staff review must use the same channel identity and policy as intake.
// Dropping policy.version or senderId turns an explicitly selected current
// channel into a legacy platform candidate, causing false directory issues.
fn reception_review_catalog_projection(full:&Value,client_id:Option<&str>)->Result<Value,String>{
    let mut catalog=management_catalog_projection(full)?;
    let directory=directory_metadata(&full["settings"]);
    catalog["settings"]["businessProfiles"]=directory["businessProfiles"].clone();
    catalog["settings"]["salesChannels"]=directory["salesChannels"].clone();
    if let Some(id)=client_id{
        if let Some(client)=full["clients"].as_array().into_iter().flatten()
            .find(|client|client["id"].as_str()==Some(id)){
            if let Some(row)=catalog["clients"].as_array_mut().and_then(|rows|
                rows.iter_mut().find(|row|row["id"].as_str()==Some(id))){
                if let Some(list)=client.get("dispatchSenders"){
                    row["dispatchSenders"]=list.clone();
                }
            }
        }
    }
    Ok(catalog)
}
fn product_catalog_projection(full:&Value)->Result<Value,String>{
    let mut catalog=management_catalog_projection(full)?;
    catalog["settings"]["priceTiers"]=full["settings"]["priceTiers"].clone();
    if let Some(groups)=full["settings"].get("catalogGroups"){catalog["settings"]["catalogGroups"]=groups.clone();}
    catalog["settings"]["salesChannels"]=directory_metadata(&full["settings"])["salesChannels"].clone();
    catalog["settings"]["businessProfiles"]=serde_json::json!(full["settings"]["businessProfiles"].as_array().into_iter().flatten().map(|r|{
        let mut row=serde_json::json!({"id":r["id"],"name":r["name"],"active":r["active"]});
        if let Some(key)=r.get("legacyCatalogKey"){row["legacyCatalogKey"]=key.clone();}
        row
    }).collect::<Vec<_>>());
    Ok(catalog)
}

#[cfg(test)]
#[test]
fn product_management_projection_keeps_independent_catalog_directory(){
    let full=serde_json::json!({"settings":{"businessProfiles":[],"catalogGroups":[
        {"id":"catalog-a","name":"Independent"}
    ]},"clients":[],"products":[],"categories":[]});
    let projected=product_catalog_projection(&full).unwrap();
    assert_eq!(bando_data_access::catalog_groups(&projected),vec![("catalog-a".to_owned(),"Independent".to_owned())]);
    assert_eq!(bando_data_access::management_scope_token(&projected,"categories"),
        bando_data_access::management_scope_token(&full,"categories"));
}

fn message_account_wire(state:&Value)->Result<Vec<Value>,String>{
    state["settings"]["accounts"].as_array().into_iter().flatten().map(|account|
        Ok(serde_json::json!({
            "id":account["id"],
            "json":serde_json::to_string(account).map_err(|error|error.to_string())?
        }))
    ).collect()
}

/// Read all reception metadata from one consistent read transaction.
/// An equal revision does not even touch core_clients.
fn read_reception_metadata(conn:&rusqlite::Connection,known:Option<u64>)
    ->Result<(Option<u64>,Option<ReceptionMetadata>),String>{
    let revision:i64=conn.query_row(
        "SELECT CASE (SELECT version FROM core_schema WHERE key='business-core') WHEN 3 THEN json_extract(payload,'$[0].revision') WHEN 2 THEN json_extract(payload,'$.revision') END FROM app_state WHERE id=1",
        [],|row|row.get(0)).map_err(|e|format!("업무 DB 리비전 확인 실패: {e}"))?;
    let revision=u64::try_from(revision).map_err(|_|"업무 DB 리비전 범위 오류")?;
    if known==Some(revision){return Ok((Some(revision),None));}
    let path:Option<String>=conn.query_row(
        "SELECT CASE (SELECT version FROM core_schema WHERE key='business-core') WHEN 3 THEN json_extract(payload,'$[0].settings.orderImageInboxDirectory') WHEN 2 THEN json_extract(payload,'$.settings.orderImageInboxDirectory') END FROM app_state WHERE id=1",
        [],|row|row.get(0)).map_err(|e|e.to_string())?;
    let raw:Option<String>=conn.query_row(
        "SELECT CASE (SELECT version FROM core_schema WHERE key='business-core') WHEN 3 THEN json_extract(payload,'$[0].settings.dispatchLocations') WHEN 2 THEN json_extract(payload,'$.settings.dispatchLocations') END FROM app_state WHERE id=1",
        [],|row|row.get(0)).map_err(|e|e.to_string())?;
    let dispatch_locations=match raw{
        Some(raw)=>Some(serde_json::from_str(&raw).map_err(|_|"출고지 설정 형식 오류")?),
        None=>Some(Value::Null),
    };
    let directory_raw:Option<String>=conn.query_row(
        "SELECT CASE (SELECT version FROM core_schema WHERE key='business-core') WHEN 3 THEN json_extract(payload,'$[0].settings') WHEN 2 THEN json_extract(payload,'$.settings') END FROM app_state WHERE id=1",
        [],|row|row.get(0)).map_err(|e|e.to_string())?;
    let directory_settings=directory_raw.map(|raw|serde_json::from_str::<Value>(&raw).map_err(|_|"사업자 설정 형식 오류")).transpose()?;
    let business_directory=directory_settings.as_ref().map(directory_metadata).unwrap_or(Value::Null);
    let price_tiers=directory_settings.as_ref().map(|v|v["priceTiers"].clone()).unwrap_or(Value::Null);
    let clients=bando_data_access::read_client_index_rows(conn)?;
    let inbox=if crate::business_state::test_launch(){
        crate::business_state::test_directory("order-image-inbox")
            .map(|p|Some(p.to_string_lossy().into_owned()))
    }else{Ok(path.map(|p|p.trim().to_owned()).filter(|p|!p.is_empty()))};
    Ok((Some(revision),Some(ReceptionMetadata{inbox,clients:Ok(clients),dispatch_locations,business_directory,price_tiers})))
}

#[derive(Default)]
pub struct LocalGateway;

// One pattern's prepared request is borrowed by its independent contexts.
pub(crate) fn prepare_learning_sources(query:&Value,state:&Value,
    scope:&std::collections::BTreeSet<Option<String>>)
    ->Result<(Vec<Value>,std::collections::BTreeMap<Option<String>,Value>),String>{
        use serde_json::json;
        use std::collections::{BTreeMap,BTreeSet};
        use crate::preview_store::fit_scope_contains;
        let revision=state["revision"].as_u64().ok_or("학습 원본 개정 누락")?;
        let mut sources=PreviewStore::learning_source_candidates(state,&query["pattern"],Some(scope));
        let mut early=BTreeMap::new();
            // Count each immutable client once; a common context uses the
            // union, but distinct client contexts never share a denominator.
            let mut counts=BTreeMap::<&str,usize>::new();
            for source in &sources{
                if let Some(client)=fit_snapshot_client_id(source){*counts.entry(client).or_default()+=1;}
            }
            for client in scope{
                let upper=client.as_deref().map_or(sources.len(),|id|counts.get(id).copied().unwrap_or(0));
                if let Some(mut result)=recognition::initial_source_upper_bound(upper)?{
                    result["inputCoverage"]=json!({"sourceUpperBoundOrders":upper,"matchedOrders":Value::Null,
                        "unavailableOrders":Value::Null,"missingOrInvalidAnalysisTimeOrders":Value::Null,
                        "missingInputDigestOrders":Value::Null,"unavailableCatalogOrders":Value::Null,
                        "unreadableBackups":Value::Null,"missingCatalogs":Value::Null,"businessRevision":revision});
                    early.insert(client.clone(),result);
                }
            }
            let remaining=scope.iter().filter(|client|!early.contains_key(*client)).cloned().collect::<BTreeSet<_>>();
            sources.retain(|source|fit_scope_contains(&remaining,fit_snapshot_client_id(source)));
        Ok((sources,early))
}
// The existing frozen-catalog lookup has one producer. The fit keeps
// matched snapshots; restoration only consumes verified digest matches.
fn resolve_learning_catalogs(business:&std::path::Path,state:&Value,
    wanted:&mut std::collections::BTreeSet<String>,force_current:bool,
    mut accept:impl FnMut(String,Value))->Result<usize,String>{
        // Same management projection used at analysis time, even when the
        // revision changed for an unrelated order. Content must match.
        if force_current||!wanted.is_empty(){
            let catalog=management_catalog_projection(state)?;
            let digest=recognition::catalog_input_digest(&catalog)?;
            if wanted.remove(&digest){accept(digest,catalog);}
            if !wanted.is_empty(){
                let catalog=reception_catalog_projection(state)?;
                let digest=recognition::catalog_input_digest(&catalog)?;
                if wanted.remove(&digest){accept(digest,catalog);}
            }
        }
        // Don't scan a backup for each order; inspect each at most once.
        // Each accepted input is referenced by digest, not cloned per order.
        let base=if force_current||!wanted.is_empty(){Some(business.parent().ok_or("기존 백업 경로 오류")?)}else{None};
        let backup_paths=if wanted.is_empty(){Vec::new()}else{
            bando_data_access::backup_service::list_backups(base.ok_or("기존 백업 경로 오류")?)?
        };
        let mut unreadable=0usize;
        if !wanted.is_empty()&&!backup_paths.is_empty(){
            let allowed=bando_data_access::backup_service::backup_dir(base.ok_or("기존 백업 경로 오류")?).canonicalize()
                .map_err(|_|"기존 백업 폴더 오류")?;
            for name in backup_paths{
                if wanted.is_empty(){break;}
                let candidate=(||->Result<Value,String>{
                    let path=std::path::PathBuf::from(name).canonicalize().map_err(|e|e.to_string())?;
                    if path.parent()!=Some(allowed.as_path()){return Err("백업 경로 불일치".into());}
                    let conn=bando_data_access::backup_service::read_backup(&path)?;
                    bando_data_access::read_v2_catalog_snapshot(&conn)
                })();
                let state=match candidate{Ok(v)=>v,Err(_)=>{unreadable+=1;continue;}};
                let catalog=match management_catalog_projection(&state){Ok(v)=>v,Err(_)=>{unreadable+=1;continue;}};
                let digest=recognition::catalog_input_digest(&catalog)?;
                if wanted.remove(&digest){accept(digest,catalog);}
                if !wanted.is_empty(){
                    let catalog=reception_catalog_projection(&state)?;
                    let digest=recognition::catalog_input_digest(&catalog)?;
                    if wanted.remove(&digest){accept(digest,catalog);}
                }
            }
        }
    Ok(unreadable)
}
pub(crate) fn verify_learning_catalogs(state:&Value,mut wanted:std::collections::BTreeSet<String>)->Result<bool,String>{
    if wanted.is_empty(){return Ok(false);}
    let business=crate::business_state::authorized_business_write_path()?.canonicalize()
        .map_err(|_|"학습 카탈로그 원본 DB 식별 실패")?;
    resolve_learning_catalogs(&business,state,&mut wanted,false,|_,_|{})?;
    Ok(wanted.is_empty())
}

pub(crate) fn prepare_learning_review(query:&Value,business:&std::path::Path,state:&Value,
    mut sources:Vec<Value>,automatic:Option<&rusqlite::Connection>)
    ->Result<(Value,Value,std::collections::BTreeSet<Option<String>>),String>{
        use serde_json::json;
        use std::collections::BTreeSet;
        let revision=state["revision"].as_u64().ok_or("학습 원본 개정 누락")?;
        if automatic.is_none(){
            // Preserve the manual diagnostic's original error ordering.
            PreviewStore::read_learning_sources(&PreviewStore::audit_read_connection()?,&mut sources,false)?;
        }
        let mut wanted=BTreeSet::new();
        for order in &sources{
            let context=&order["confirmationSnapshot"]["recognitionBaseline"]["initialAnalysis"]["recognitionContext"];
            if context["analysisAt"].as_str().is_some_and(|s|chrono::DateTime::parse_from_rfc3339(s).is_ok()){
                if let Some(d)=context["catalogInputDigest"].as_str().filter(|s|s.len()==64){
                    wanted.insert(d.to_owned());
                }
            }
        }
        let mut catalogs=serde_json::Map::new();
        let unreadable=resolve_learning_catalogs(business,state,&mut wanted,automatic.is_none(),|digest,catalog|{
            catalogs.insert(digest,catalog);
        })?;
        let mut unavailable=0usize;
        let mut missing_time=0usize;let mut missing_digest=0usize;let mut missing_catalog=0usize;
        sources.retain(|source|{
            let context=&source["confirmationSnapshot"]["recognitionBaseline"]["initialAnalysis"]["recognitionContext"];
            if !context["analysisAt"].as_str().is_some_and(|s|chrono::DateTime::parse_from_rfc3339(s).is_ok()){
                unavailable+=1;missing_time+=1;return false;
            }
            let Some(digest)=context["catalogInputDigest"].as_str().filter(|s|s.len()==64)
                else{unavailable+=1;missing_digest+=1;return false;};
            if !catalogs.contains_key(digest){
                unavailable+=1;missing_catalog+=1;return false;
            }
            true
        });
        // Only sources that can still enter this frozen request can make
        // audit evidence fail. Unavailable time/catalog cannot be repaired
        // by an audit-only change in this request.
        let failed_audits=if let Some(conn)=automatic{
            if sources.is_empty(){BTreeSet::new()}else{PreviewStore::read_learning_sources(conn,&mut sources,true)?}
        }else{BTreeSet::new()};
        let orders=sources.into_iter().map(|source|{
            let at=source["confirmationSnapshot"]["recognitionBaseline"]["initialAnalysis"]["recognitionContext"]["analysisAt"].clone();
            json!({"analysisAt":at,"sourceOrder":source})
        }).collect::<Vec<_>>();
        let mut request=query.clone();
        let obj=request.as_object_mut().ok_or("학습 진단 요청 형식 오류")?;
        obj.insert("orders".into(),json!(orders));
        obj.insert("frozenCatalogs".into(),Value::Object(catalogs));
        let coverage=json!({"matchedOrders":orders.len(),"unavailableOrders":unavailable,
            "missingOrInvalidAnalysisTimeOrders":missing_time,"missingInputDigestOrders":missing_digest,
            "unavailableCatalogOrders":missing_catalog,
            "unreadableBackups":unreadable,"missingCatalogs":wanted.len(),"businessRevision":revision});
        Ok((request,coverage,failed_audits))
}
fn verify_learning_revision(business:&std::path::Path,revision:u64)->Result<(),String>{
    if crate::business_state::authorized_business_write_path()?.canonicalize()
        .map_err(|_|"업무 DB 식별 실패")?!=business{return Err("학습 원본 DB 변경".into());}
    let conn=rusqlite::Connection::open_with_flags(business,rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e|e.to_string())?;
    let current:u64=conn.query_row("SELECT json_extract(payload,'$.revision') FROM app_state WHERE id=1",[],|r|r.get(0))
        .map_err(|e|e.to_string())?;
    if current!=revision{return Err("학습 원본 변경: 진단 보류".into());}
    Ok(())
}
fn analyze_local_order(mut payload:Value,evidence:Option<Value>,capture_address_enrichment:bool)->Result<Value,String>{
    if let Some(input)=payload.as_object_mut(){
        input.remove("officialAddressEvidence");
        input.remove("includeLocalAddressEnrichment");
        if capture_address_enrichment&&cfg!(windows)&&!cfg!(test){
            input.insert("includeLocalAddressEnrichment".into(),Value::Bool(true));
        }
        if let Some(value)=evidence.as_ref(){
            input.insert("officialAddressEvidence".into(),value.clone());
        }
    }
    let mut result=recognition::analyze_order_with_stored_profiles(payload,|pattern,client|
        PreviewStore::stored_type_profiles(pattern,client,false).unwrap_or_default())?;
    if let (Some(output),Some(value))=(result.as_object_mut(),evidence){
        output.insert("officialAddressEvidence".into(),value);
    }
    Ok(result)
}
impl BandoGateway for LocalGateway {
    fn analyze_reception_order(&self,payload:Value,frozen_address_evidence:Option<&Value>)->Result<Value,String>{
        let evidence=match frozen_address_evidence{
            Some(value)=>(!value.is_null()).then(||value.clone()),
            None=>payload.get("raw").and_then(Value::as_str)
                .and_then(crate::address_service::official_source_evidence),
        };
        analyze_local_order(payload,evidence,true)
    }

    fn reception_metadata(&self,known:Option<u64>)
        ->Result<(Option<u64>,Option<ReceptionMetadata>),String>{
        if !std::env::var_os("BANDO_EGUI_BUSINESS_DB").is_some_and(|p|!p.is_empty()){
            let saved=crate::settings_store::load();
            let dispatch_locations=saved.as_ref().ok().map(|v|v["settings"]["dispatchLocations"].clone());
        let business_directory=saved.as_ref().ok().map(|v|directory_metadata(&v["settings"])).unwrap_or(Value::Null);
        let price_tiers=saved.as_ref().ok().map(|v|v["settings"]["priceTiers"].clone()).unwrap_or(Value::Null);
            let inbox=saved.map(|v|inbox_path(&v["settings"]));
            let clients=crate::client_directory::attach(serde_json::json!({}))
                .and_then(|v|v.get("clients").and_then(Value::as_array).cloned()
                    .ok_or("거래처 목록 형식 오류".into()));
            return Ok((None,Some(ReceptionMetadata{inbox,clients,dispatch_locations,business_directory,price_tiers})));
        }
        if std::env::var_os("BANDO_EGUI_CLIENT_INDEX").is_some_and(|p|!p.is_empty()){
            return Err("JSON 거래처 인덱스와 운영 DB를 동시에 사용할 수 없습니다.".into());
        }
        let mut conn=crate::business_state::open_bound_business_connection(
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        conn.busy_timeout(std::time::Duration::from_secs(2)).map_err(|e|e.to_string())?;
        let tx=conn.transaction().map_err(|e|e.to_string())?;
        let result=read_reception_metadata(&tx,known)?;
        tx.commit().map_err(|e|e.to_string())?;
        Ok(result)
    }

    fn load_catalog(&self) -> Result<Value, String> {
        // When a live master DB is explicitly selected, recognition must use
        // the same product IDs, variants and aliases as the native price
        // engine. Never parse against a possibly stale embedded seed and
        // calculate prices against a different production catalog.
        if std::env::var_os("BANDO_EGUI_BUSINESS_DB")
            .is_some_and(|value| !value.is_empty())
        {
            let full = crate::business_state::load_catalog()?;
            return management_catalog_projection(&full);
        }
        let catalog=PreviewStore::initialize()?.load_catalog()?;
        // No shadow customer master; an exported index is read-only.
        crate::client_directory::attach(catalog)
    }
    fn load_product_catalog(&self)->Result<Value,String>{
        if std::env::var_os("BANDO_EGUI_BUSINESS_DB").is_some_and(|p|!p.is_empty()){
            product_catalog_projection(&crate::business_state::load_catalog()?)
        }else{self.load_catalog()}
    }
    fn load_reception_catalog(&self)->Result<Value,String>{
        if std::env::var_os("BANDO_EGUI_BUSINESS_DB").is_some_and(|p|!p.is_empty()){
            let full=crate::business_state::load_reception_catalog()?;
            let mut catalog=reception_catalog_projection(&full)?;
            catalog["confirmedTitleCounts"]=full["confirmedTitleCounts"].clone();
            Ok(catalog)
        }else{self.load_catalog()}
    }
    fn load_reception_review_catalog(&self,client_id:Option<&str>)->Result<Value,String>{
        if std::env::var_os("BANDO_EGUI_BUSINESS_DB").is_some_and(|p|!p.is_empty()){
            reception_review_catalog_projection(&crate::business_state::load_catalog()?,client_id)
        }else{self.load_catalog()}
    }
    fn load_client_master(&self) -> Result<Value,String> {
        crate::client_master::load()
    }
    fn mutate_client_master(&self,expected:Value,action:&str,client:Value)
        -> Result<Value,String> {
        crate::client_master::mutate(expected,action,client)
    }
    fn archive_client_workbook(&self)->Result<String,String>{crate::client_master::archive_workbook()}
    #[cfg(windows)]
    fn preview_client_workbook(&self,source:Value)->Result<Value,String>{crate::client_master::preview_workbook(source)}
    #[cfg(windows)]
    fn preview_client_address_reconciliation(&self)->Result<Value,String>{crate::client_master::preview_address_reconciliation()}
    fn apply_client_workbook(&self,review:Value)->Result<Value,String>{crate::client_master::apply_workbook(review)}
    fn load_settings(&self)->Result<Value,String>{
        crate::settings_store::load()
    }
    fn patch_settings(&self,changes:Value,expected:Value)->Result<Value,String>{
        crate::settings_store::patch(changes,expected)
    }
    fn preview_account_transfer(&self,revision:u64,source:&str)->Result<Value,String>{crate::settings_store::preview_account_transfer(revision,source)}
    fn transfer_account(&self,request:Value)->Result<Value,String>{crate::settings_store::transfer_account(request)}
    fn dispatch_location_usage(&self,revision:u64)->Result<Value,String>{crate::settings_store::dispatch_location_usage(revision)}
    fn transfer_dispatch(&self,request:Value)->Result<Value,String>{crate::settings_store::transfer_dispatch(request)}
    fn model_group_write_enabled(&self)->bool{
        crate::business_state::ui_business_write_available()
    }
    fn patch_model_groups(&self,groups:Value,expected:Value)->Result<Value,String>{
        crate::business_state::authorized_business_write_path()?;
        if !groups.is_object() {
            return Err("모델군 목록은 객체여야 합니다.".into());
        }
        let current=self.load_catalog()?;
        crate::catalog_query_bridge::validate_model_groups(&current,&groups)?;
        // React ColorGuidanceManager requires an operating DB backup BEFORE
        // each model-family change. Keep this existing backup operation.
        self.settings_data("backup",None)?;
        // The settings CLI is no longer involved in saving model families.
        // The shared service implements the original per-key CAS + native
        // Rust model-group validation inside one revision-checked writer.
        use rusqlite::OpenFlags;
        let mut conn=crate::business_state::open_bound_business_connection(OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        conn.execute_batch("PRAGMA foreign_keys=ON;")
            .map_err(|e|e.to_string())?;
        let saved=bando_data_access::patch_model_groups_v2(
            &mut conn,&groups,&expected
        )?;
        drop(conn);
        management_catalog_projection(&saved)
    }
    fn settings_data(&self,operation:&str,filename:Option<&str>)->Result<Value,String>{
        crate::settings_store::data(operation,filename)
    }
    fn load_business_state(&self) -> Result<Value, String> {
        crate::business_state::load()
    }
    fn review_product_recommendations(&self,client:&str,requests:Vec<Value>)->Result<Value,String>{
        if self.isolated_client_identity_link(){
            return self.execute(ReadOperation::ReviewProductRecommendations,
                serde_json::json!({"state":self.load_catalog()?,"clientId":client,"requests":requests}));
        }
        let snapshot=crate::business_state::load_recommendation_state(client)?;
        crate::catalog_query_bridge::review_prepared_recommendations(snapshot,
            &serde_json::json!({"clientId":client,"requests":requests}))
    }
    fn isolated_client_identity_link(&self)->bool {
        std::env::var_os("BANDO_EGUI_BUSINESS_DB")
            .is_none_or(|value|value.is_empty())
    }
    fn product_write_enabled(&self)->bool{
        crate::business_state::ui_business_write_available()
    }
    fn mutate_product(&self,revision:u64,action:&str,data:Value)
        -> Result<Value,String>{
        use rusqlite::OpenFlags;
        // The explicit path is validated against the Tauri test DB in
        // debug/developer mode; never fall back to egui's preview SQLite.
        let request=serde_json::json!({
            "expectedRevision":revision,"action":action,"data":data,
        });
        let limit=if action=="apply_product_workbook"{60_000_000}else{2_000_000};
        if request.to_string().len()>limit{
            return Err("상품 변경 요청이 허용 크기를 초과했습니다.".into());
        }
        let mut conn=crate::business_state::open_bound_business_connection(OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        conn.execute_batch("PRAGMA foreign_keys=ON;")
            .map_err(|e|e.to_string())?;
        // All seven original catalog operations and price CAS now run
        // in-process. The shared writer owns the commit and revision check.
        let saved=bando_data_access::patch_product_v2(&mut conn,&request)?;
        drop(conn);
        let mut catalog=product_catalog_projection(&saved)?;
        for key in ["productSalesChannelResult","productDispatchLocationResult"]{
            if let Some(result)=saved.get(key){catalog[key]=result.clone();}
        }
        Ok(catalog)
    }
    fn mutate_excel_workflow(
        &self,revision:u64,action:&str,shipment_id:&str,
        queue_id:&str,origin:&str,value:Value,
    )->Result<Value,String>{
        crate::excel_service::workflow_action(
            revision,action,shipment_id,queue_id,origin,value
        )
    }
    fn excel_write_enabled(&self)->bool{crate::excel_service::ui_writable()}
    fn shipment_memo_write_enabled(&self)->bool{
        crate::business_state::ui_business_write_available()
    }
    fn save_quick_driver_phone(&self,revision:u64,shipment_id:&str,phone:&str)->Result<Value,String>{
        crate::order_history_memo::save_quick_phone(revision,shipment_id,phone)
    }
    fn save_shipment_management_memo(
        &self,revision:u64,shipment_id:&str,memo:&str
    )->Result<Value,String>{
        crate::order_history_memo::save(revision,shipment_id,memo)
    }
    fn export_excel(&self,origin:&str,ids:&[String])->Result<Value,String>{
        crate::excel_service::create(origin,ids)
    }
    fn open_excel_file(&self,id:&str)->Result<(),String>{
        crate::excel_service::open_file(id)
    }
    fn open_excel_folder(&self,id:Option<&str>,origin:Option<&str>)->Result<(),String>{
        if let Some(id)=id{crate::excel_service::open_directory(id)}
        else if let Some(origin)=origin{crate::excel_service::open_daily(origin)}
        else{Err("열어 볼 Excel 폴더를 선택하세요.".into())}
    }
    fn archive_product_workbook(&self)->Result<String,String>{
        let state=self.load_business_state()?;
        let bytes=crate::product_excel::export(&state)?;
        let path=crate::excel_service::archive_product_workbook(&state,&bytes)?;
        Ok(path.to_string_lossy().to_string())
    }
    fn open_product_export_folder(&self,path:&std::path::Path)->Result<(),String>{
        if !path.is_absolute()||!path.is_file(){
            return Err("저장된 상품 Excel 파일 위치를 확인할 수 없습니다.".into())
        }
        let folder=path.parent().ok_or("상품 Excel 저장 폴더를 찾지 못했습니다.")?;
        open::that(folder).map_err(|e|format!("상품 Excel 폴더 열기 실패: {e}"))
    }
    #[cfg(windows)]
    fn preview_product_workbook(&self,source:Value)->Result<Value,String>{
        if source.to_string().len()>40_000_000{
            return Err("상품 Excel 검토 요청이 허용 크기를 초과했습니다.".into());
        }
        let snapshot=self.load_business_state()?;
        bando_data_access::preview_unified_product_workbook(&snapshot,&source)
    }
    fn apply_product_workbook(&self,preview:Value)->Result<Value,String>{
        crate::business_state::authorized_business_write_path()?;
        let revision=preview["revision"].as_u64()
            .ok_or("상품 Excel 검토 리비전을 확인할 수 없습니다.")?;
        let now=self.load_business_state()?;
        if now["revision"].as_u64()!=Some(revision){
            return Err("검토 후 데이터가 변경되었습니다. 파일을 다시 검증하세요.".into());
        }
        if !preview["rows"].as_array().is_some_and(|rows|!rows.is_empty()) ||
            preview["rows"].as_array().is_some_and(|rows|rows.iter().any(|row|
                matches!(row["status"].as_str(),Some("ERROR"|"HOLD")))){
            return Err("상품 Excel에 오류나 중복 의심 항목이 있습니다. 변경사항을 저장하지 않습니다.".into());
        }
        if preview["createdProducts"].as_u64().unwrap_or(0)==0 &&
            preview["updatedProducts"].as_u64().unwrap_or(0)==0 &&
            preview["createdOptions"].as_u64().unwrap_or(0)==0 &&
            preview["updatedOptions"].as_u64().unwrap_or(0)==0 {
            return Err("상품 Excel에 저장할 변경사항이 없습니다.".into());
        }
        // Product Excel must create the original mandatory manual backup.
        // Settings-write permission is unrelated to product-write permission.
        // Use the native backup service, the same authorized business DB
        // path, and then the existing revision-checked product writer.
        let path=crate::business_state::authorized_business_write_path()?;
        let conn=crate::business_state::open_business_connection(
            &path,rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE
        )?;
        conn.execute_batch("PRAGMA foreign_keys=ON;")
            .map_err(|e|e.to_string())?;
        let base=conn.backup_base(true)?
            .ok_or("운영 백업 폴더를 확인할 수 없습니다.")?;
        bando_data_access::backup_service::manual_backup(&conn,&base)?;
        drop(conn);
        self.mutate_product(revision,"apply_product_workbook",serde_json::json!({"preview":preview}))
    }
    fn shipping_write_enabled(&self) -> bool {
        crate::business_state::ui_business_write_available()
    }
    fn mutate_shipping(&self,revision:u64,action:&str,data:Value)
        -> Result<Value,String> {
        use rusqlite::OpenFlags;
        // Preserve the existing helper's request-size contract.
        let request=serde_json::json!({
            "expectedRevision":revision,"action":action,"data":&data,
        }).to_string();
        if request.is_empty() || request.len()>2_000_000 {
            return Err("운임 변경 요청 크기가 허용 범위를 초과했습니다.".into());
        }
        // Direct native Rust call. No Tauri EXE or process IPC is involved.
        let mut conn=crate::business_state::open_bound_business_connection(OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        conn.execute_batch("PRAGMA foreign_keys=ON;")
            .map_err(|e|e.to_string())?;
        let committed=bando_data_access::update_v2_entity_if_changed(&mut conn,true,|before|{
        let current=before["revision"].as_u64().ok_or("운영 DB 리비전 오류")?;
        if action=="delete_amount_tariff"||(action=="set_amount_tariff_active"&&data["active"]==false){
            let record=before["shipping"]["amountTariffs"].as_array().into_iter().flatten()
                .find(|r|r["id"]==data["tariffId"]).ok_or("등록된 금액별 운임 정책을 선택하세요.")?;
            let source=crate::preview_store::PreviewStore::load_initialized_source()?;
            use bando_data_access::native_rules::amount_freight::tariff_record_reference;
            for draft in &source.drafts{
                if [draft.pricing_preview.as_ref(),draft.manual_model.as_ref(),draft.analysis_evidence.as_ref()]
                    .into_iter().flatten().any(|value|tariff_record_reference(value,record))||
                    draft.edit_history.iter().any(|value|tariff_record_reference(value,record))||
                    before["settings"]["salesChannels"].as_array().into_iter().flatten()
                        .any(|channel|draft.sales_channel_id.as_deref().is_some_and(|id|channel["id"].as_str()==Some(id))&&tariff_record_reference(channel,record)){
                    return Err("미확정 주문에서 사용하는 금액별 운임 정책입니다.".into());
                }
            }
        }
        if let Some(token)=data["expectedScope"].as_str(){
            if token!=bando_data_access::management_scope_token(before,"shipping"){
                return Err("운임 기준 또는 배송 그룹 구성이 변경되었습니다. 입력 내용을 유지합니다.".into());
            }
        }else if current!=revision{
            return Err("다른 작업에서 데이터가 수정되었습니다. 다시 불러오세요.".into());
        }
        let apply=|base:&Value,kind:&str,input:&Value|->Result<Value,String>{
            let payload=bando_data_access::shipping_action::action_payload(kind,input,base)?;
            // Execute the SAME original Rust shipping mutation rule as Tauri.
            let result=rules::execute("apply_shipping_action",payload)?;
            if let Some(state)=result.get("state"){Ok(state.clone())}
            else if let Some(shipping)=result.get("shipping"){
                let mut snapshot=base.clone();snapshot["shipping"]=shipping.clone();Ok(snapshot)
            }else{Err("Rust 운임 처리 결과를 확인할 수 없습니다.".into())}
        };
        // One group editor, one SQLite commit: reuse both authoritative
        // operations on the same candidate, never commit a partial rename.
        let mut next=if action=="edit_group"{
            let mut candidate=before.clone();
            if let Some(name)=data.get("name"){
                candidate=apply(&candidate,"rename_group",&serde_json::json!({"groupId":data["groupId"],"name":name}))?;
            }
            if let Some(rule)=data.get("rule"){
                candidate=apply(&candidate,"save_group_rule",&serde_json::json!({"groupId":data["groupId"],"rule":rule}))?;
            }
            candidate
        }else{apply(before,action,&data)?};
        next["revision"]=serde_json::json!(current);
        Ok((next!=*before).then_some(next))
        })?;
        drop(conn);
        let projection=crate::management_queries::project_freight(self,&committed)?;
        Ok(serde_json::json!({"state":committed,"projection":projection}))
    }
    fn supports_scoped_freight_refresh(&self)->bool{true}
    fn prepare_workflow_preview(&self,state:&mut Value)->Result<(),String>{
        rules::refresh_pending_freight_preview(state)
    }
    fn workflow_write_enabled(&self)->bool{
        // A named, pre-existing v2 database is the user's explicit binding.
        // The writer guard restricts debug Windows to the developer TEST DB.
        crate::business_state::ui_business_write_available()
    }
    fn mutate_workflow(
        &self,expected_revision:u64,action:&str,args:Value
    )->Result<Value,String>{
        use rusqlite::OpenFlags;
        // These are the existing React/Rust actions, not UI-invented stages.
        let group_delete=matches!(action,"delete_group"|"restore_group");
        if !group_delete && !matches!(
            action,
            "advance_group"|"undo_group"|"confirm_group_payment"|"process_group"
            |"detach_shipment"|"regroup_shipment"|"set_shipment_freight"|"record_message_copy"
            |"change_confirmed_dispatch_origin"|"edit_confirmed_recipient"
            |"approve_renotice"|"cancel_renotice_approval"
        ){
            return Err("지원하지 않는 주문 묶음 작업입니다.".into());
        }
        let mut conn=crate::business_state::open_bound_business_connection(OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        conn.execute_batch("PRAGMA foreign_keys=ON;")
            .map_err(|error|error.to_string())?;
        let profile=std::env::var_os("BANDO_EGUI_PROFILE_WORKFLOW").is_some();
        let started=std::time::Instant::now();
        let mut previous=started;
        let mut checkpoint=|phase:&str|{
            let now=std::time::Instant::now();
            if profile{
                eprintln!("[workflow-perf] action={action} phase={phase} ms={:.3} total_ms={:.3}",
                    now.duration_since(previous).as_secs_f64()*1000.0,
                    now.duration_since(started).as_secs_f64()*1000.0);
            }
            previous=now;
        };
        let scoped_freight=action=="set_shipment_freight" && args.get("draft").is_none();
        let scoped_group_move=matches!(action,"detach_shipment"|"regroup_shipment");
        let scoped_shipment=scoped_freight || scoped_group_move;
        let confirmed_order_edit=matches!(action,"change_confirmed_dispatch_origin"|"edit_confirmed_recipient");
        let learning_relevant=!scoped_shipment&&matches!(action,"advance_group"|"undo_group"|
            "delete_group"|"restore_group"|"edit_confirmed_recipient"|"change_confirmed_dispatch_origin");
        let mut before_learning=std::collections::BTreeMap::new();
        let mutate=|before:&Value|->Result<Value,String>{
        if learning_relevant{
            let ids=learning_lifecycle_order_ids(before,&args);
            let requested=ids.iter().map(String::as_str).collect::<Vec<_>>();
            let inputs=crate::preview_store::learning_inputs(before,&requested);
            before_learning.extend(ids.into_iter().zip(inputs));
        }
        checkpoint("read_snapshot");
        // An unconfirmed egui draft may enter the operational ledger ONLY
        // through the explicit first-stage approval. The full Order is a
        // fresh native quote result, not the isolated WorkingReception row.
        if let Some(draft)=args.get("draft"){
            if !draft.is_object() || group_delete || action!="advance_group"{
                return Err("미확정 발주서는 첫 번째 주문 확인 단계에서만 확정할 수 있습니다.".into());
            }
            let draft_id=draft.get("id").and_then(Value::as_str)
                .filter(|id|!id.trim().is_empty())
                .ok_or("미확정 발주서 ID가 없습니다.")?;
            let expected_group=format!("group:{draft_id}");
            if args["groupId"].as_str()!=Some(expected_group.as_str()){
                return Err("미확정 발주서와 업무 묶음 ID가 일치하지 않습니다.".into());
            }
            if before["orders"].as_array().is_some_and(|orders|orders.iter().any(|order|
                order.get("id").and_then(Value::as_str)==Some(draft_id)
            )){
                return Err("이미 운영 주문으로 등록된 발주서입니다.".into());
            }
            let direct=rules::is_direct_shipment(draft);
            if draft["receptionVersion"].as_i64()!=Some(1) ||
                draft.get("confirmedAt").is_some_and(|value|!value.is_null()) ||
                draft["pricesLocked"]==Value::Bool(true) ||
                (!direct && !["AGENCY","DEALER"].contains(&draft["orderType"].as_str().unwrap_or(""))){
                return Err("정식 확정 대상이 아닌 미확정 발주서입니다.".into());
            }
            if draft["recipients"].as_array().is_none_or(|rows|rows.is_empty()){
                return Err("수취인별 배송 건이 없어 주문을 확정할 수 없습니다.".into());
            }
            if direct{
                if draft["clientId"].as_str()!=Some("") ||
                    draft["clientSnapshot"]!=rules::reception_retail_party(before,draft)?{
                    return Err("직접발송의 주문처 정보가 현재 설정과 일치하지 않습니다.".into());
                }
            }else{
            let client_id=draft["clientId"].as_str()
                .filter(|id|!id.trim().is_empty())
                .ok_or("거래처를 먼저 선택하세요.")?;
            let client_exists=before["clients"].as_array().is_some_and(|clients|
                clients.iter().any(|client|
                    client["id"].as_str()==Some(client_id) &&
                    client.get("deletedAt").is_none_or(|value|
                        value.is_null() || value.as_str()==Some("")
                    ) &&
                    client["active"]!=Value::Bool(false)
                )
            );
            if !client_exists{
                return Err("선택한 거래처가 현재 운영 명단에 없습니다. 다시 선택하세요.".into());
            }
            }
        }
        let now=chrono::Utc::now().to_rfc3339();
        let event_id=uuid::Uuid::new_v4().to_string();
        let actor=before["settings"]["operatorName"].as_str()
            .filter(|name|!name.trim().is_empty())
            .unwrap_or("사용자(이름 미설정)").to_owned();
        if confirmed_order_edit{
            let result=rules::execute("order_edit_rules",serde_json::json!({
                "action":action,"state":before,"shipmentId":args["shipmentId"],
                "groupId":args["groupId"],"origin":args["origin"],
                "change":args["change"],"now":now,"eventSeed":event_id
            }))?;
            return result.get("state").cloned()
                .ok_or("확정 주문 수정 결과에 상태가 없습니다.".into());
        }
        let request=if action=="record_message_copy"{
            // Copy evidence must describe the same current native message.
            // Never reconcile or mutate prices as a side effect of copying.
            let group_id=args["groupId"].as_str().ok_or("주문 묶음 ID 누락")?;
            let group_active=before["workflow"]["groups"].as_array().is_some_and(|groups|
                groups.iter().any(|group|group["id"].as_str()==Some(group_id)
                    && group["deletedAt"].is_null()));
            let shipment_active=before["workflow"]["shipments"].as_array().is_some_and(|ships|
                ships.iter().any(|ship|ship["groupId"].as_str()==Some(group_id)
                    && ship["transferred"]!=true && ship["legacyArchived"]!=true));
            if !group_active || !shipment_active{
                return Err("처리 중인 주문 묶음을 다시 선택하세요.".into());
            }
            let wire=message_account_wire(&before)?;
            let current=output::execute("render_automatic_message",serde_json::json!({
                "state":&before,"groupId":group_id,
                "includeLinks":args["includeLinks"].as_bool().unwrap_or(false),"accountWire":wire
            }))?;
            let copy_type=match current["phase"].as_str(){
                Some("request")=>"REQUEST",
                Some("payment") if current["paymentIssues"].as_array().is_some_and(|v|v.is_empty())=>"PAYMENT",
                _=>return Err("복사 가능한 계좌 안내 메시지가 아닙니다.".into())
            };
            if args["copyType"].as_str()!=Some(copy_type) ||
                current["text"]!=args["messageText"] ||
                (copy_type=="PAYMENT" && (current["signature"].as_str().is_none_or(str::is_empty)
                    || current["signature"]!=args["signature"])){
                return Err("복사 후 안내 내용이 변경되었습니다. 최신 메시지를 다시 복사하세요.".into());
            }
            serde_json::json!({
                "state":&before,"groupId":group_id,"copyType":copy_type,
                "signature":current["signature"],"token":args["token"],
                "now":now,"eventId":event_id
            })
        }else if group_delete {
            serde_json::json!({
                "state":&before,"action":action,
                "groupId":args["groupId"],"now":now,"eventId":event_id
            })
        }else{
            // Reconcile changes to prices, tariff signatures and late
            // corrections before attempting the transition. The native
            // reducer produces all immutable audit entries and validations.
            let reconciled=if scoped_shipment{
                // The native engine resolves the order from the shipment,
                // not from a UI-provided order ID. Reconcile only that order
                // and its split groups; global validation and CAS remain.
                rules::execute("reconcile_shipment_workflow",serde_json::json!({
                    "state":&before,"now":now,
                    "shipmentId":args["shipmentId"],"groupId":args["groupId"],
                    "eventSeed":event_id
                }))?
            }else{
                let count=(12*before["workflow"]["shipments"]
                    .as_array().map(Vec::len).unwrap_or(0)
                    +8*before["orders"].as_array().map(Vec::len).unwrap_or(0)+64)
                    .max(256);
                if count>15000{
                    return Err("재검증 이벤트 수가 허용 범위를 초과했습니다.".into());
                }
                let event_ids=(0..count).map(|_|
                    uuid::Uuid::new_v4().to_string()).collect::<Vec<_>>();
                let mut reconcile_payload=serde_json::json!({
                    "state":&before,"now":now,"eventIds":event_ids
                });
                // Draft confirmation and other transitions retain the full
                // reconciliation and their existing audit wire contract.
                if let Some(draft)=args.get("draft"){
                    reconcile_payload["draft"]=draft.clone();
                }
                rules::execute("reconcile_workflow",reconcile_payload)?
            };
            checkpoint("reconcile");
            let prepared=reconciled.get("state")
                .ok_or("업무 재검증 결과에 상태가 없습니다.")?;
            let evaluation=if action=="advance_group"{
                rules::execute("evaluate_workflow",serde_json::json!({
                    "state":prepared,"groupId":args["groupId"]
                }))?
            }else{Value::Null};
            let next_step=if action=="advance_group"{
                Some(evaluation["nextStep"].as_u64().ok_or("다음 진행 단계를 확인하지 못했습니다.")?)
            }else{None};
            let payment_message=if next_step==Some(3){
                // A prior copy is only evidence for this exact financial
                // signature. The alternative delivery path needs explicit staff approval.
                if args["ack"]!=true && evaluation["renoticeApproved"]!=true{
                    let wire=message_account_wire(prepared)?;
                    let status=output::execute("payment_copy_status",serde_json::json!({
                        "state":prepared,"groupId":args["groupId"],
                        "accountWire":wire,"mode":"payment_copy_status"
                    }))?;
                    if status["copied"]!=true{
                        return Err("현재 계좌 안내 메시지의 복사 기록이 없습니다. 다시 복사하거나 다른 방법으로 전달했는지 확인하세요.".into());
                    }
                }
                Some(output::execute("render_payment_notice",
                    serde_json::json!({
                        "state":prepared,"groupId":args["groupId"]
                    })
                )?.get("payment").and_then(Value::as_str)
                    .ok_or("입금 안내 문구를 생성하지 못했습니다.")?.to_owned())
            }else{None};
            // Freight can invalidate only the target shipment's confirmations
            // plus its own stage recheck. Keep UUID audit identities but do
            // not allocate a fixed pool for every single-cell edit.
            let audit_count=if action=="set_shipment_freight"{
                let shipment_id=args["shipmentId"].as_str();
                let needs_recheck=prepared["workflow"]["shipments"].as_array()
                    .is_some_and(|ships|ships.iter().any(|ship|
                        shipment_id.is_some() && ship["id"].as_str()==shipment_id &&
                        ship["step"].as_i64().unwrap_or(0)>1));
                if needs_recheck{
                    1+prepared["workflow"]["confirmations"].as_array()
                        .map(|rows|rows.iter().filter(|row|
                            row["shipmentIds"].as_array().is_some_and(|ids|
                                ids.iter().any(|id|id.as_str()==shipment_id))
                        ).count()).unwrap_or(0)
                }else{0}
            }else if scoped_group_move{
                // Both group moves append their single event using eventId.
                // Reconciliation already emits any necessary scoped audit events.
                0
            }else{2048};
            let audit_ids=(0..audit_count).map(|_|
                uuid::Uuid::new_v4().to_string()).collect::<Vec<_>>();
            let mut request=serde_json::json!({
                "state":prepared,"action":action,"now":now,"actor":actor,
                "eventId":event_id,"auditEventIds":audit_ids,
                "newGroupId":uuid::Uuid::new_v4().to_string(),
                "confirmationId":uuid::Uuid::new_v4().to_string(),
                "noticeId":uuid::Uuid::new_v4().to_string()
            });
            let extras=args.as_object()
                .ok_or("주문 묶음 작업 인자 형식이 올바르지 않습니다.")?;
            let object=request.as_object_mut().ok_or("업무 요청 형식 오류")?;
            for (key,value) in extras{
                if matches!(key.as_str(),
                    "groupId"|"shipmentId"|"targetGroupId"|"ack"|
                    "origin"|"value"|"appliedCharge"|"freightCode"|"remoteChecked"|"approvalBasis"|"quickDelivery"|"fulfillmentMethod"|"alreadyPaidAmount"
                ){
                    object.insert(key.clone(),value.clone());
                }
            }
            if let Some(payment_message)=payment_message{
                object.insert("paymentMessage".into(),
                    Value::String(payment_message));
            }
            request
        };
        let op=if action=="record_message_copy"{"record_message_copy"}
            else if group_delete{"apply_group_action"}
            else{"apply_workflow_action"};
        let result=rules::execute(op,request)?;
        checkpoint("apply_action");
        let mut changed=result.get("state")
            .ok_or("업무 처리 결과에 상태가 없습니다.")?.clone();
        if !scoped_shipment{
            // This is the actual transactional before-image and reducer
            // result, not a later reconstruction of historical membership.
            crate::preview_store::record_committed_whole_cancellations(before,&mut changed)?;
            rules::execute("validate_workflow",serde_json::json!({
                "state":&changed,"before":&before
            }))?;
            checkpoint("validate");
            if &changed==before{
                return Err("현재 상태에서 수행할 변경이 없습니다.".into());
            }
        }
        Ok(changed)
        };
        let mut verified=if scoped_shipment{
            let shipment_id=args["shipmentId"].as_str().ok_or("배송 건 ID 누락")?;
            let group_id=args["groupId"].as_str().ok_or("주문 묶음 ID 누락")?;
            let (mut state,stable)=bando_data_access::update_v2_shipment_snapshot(
                &mut conn,expected_revision,shipment_id,group_id,mutate)?;
            // Transient response metadata only, never written to SQLite.
            // A fallback may include catalog normalization or trigger effects.
            state["_scopedShipmentRefresh"]=Value::Bool(stable);
            state
        }else{
            bando_data_access::update_v2_snapshot(
                &mut conn,expected_revision,true,mutate)?
        };
        // Same transactional before-image, validation, write, and persisted
        // projection verification. A concurrent update cannot be mistaken
        // for a failed commit after the employee's own write succeeded.
        checkpoint("write_verify_commit");
        if learning_relevant{
            let mut ids=before_learning.keys().cloned().collect::<std::collections::BTreeSet<_>>();
            ids.extend(learning_lifecycle_order_ids(&verified,&args));
            let requested=ids.iter().map(String::as_str).collect::<Vec<_>>();
            let inputs=crate::preview_store::learning_inputs(&verified,&requested);
            let changed=ids.iter().zip(inputs).filter_map(|(id,input)|
                (before_learning.get(id)!=Some(&input)).then(||id.clone())).collect::<Vec<_>>();
            // Cancellation and restore may change the approval's workflow
            // history without changing the ordinary recognition input.
            let approval_ids=if matches!(action,"undo_group"|"delete_group"|"restore_group"|"edit_confirmed_recipient"){
                ids.into_iter().collect::<Vec<_>>()
            }else{changed.clone()};
            if PreviewStore::synchronize_learning(&verified,&changed,&approval_ids,
                recognition::summarize_confirmation_with_comparison).is_err(){
                // The operational transaction succeeded. The derived
                // ledger remains pending; do not report the order failed.
                verified["_recognitionLearningPending"]=Value::Bool(true);
                eprintln!("recognition learning contribution pending");
            }
            // Independent successful deltas may already have committed
            // review generations even if another order/approval is held.
            if !changed.is_empty(){request_learning_review();}
        }else if scoped_group_move{
            // The scoped writer exposes the changed shipment's own order;
            // do not treat unrelated orders missing from its projection as
            // deleted or recompute their ordinary learning contributions.
            let ids=verified["workflow"]["shipments"].as_array().into_iter().flatten()
                .filter(|s|s["id"]==args["shipmentId"])
                .filter_map(|s|s["orderId"].as_str().map(str::to_owned))
                .collect::<Vec<_>>();
            if PreviewStore::synchronize_learning(&verified,&[],&ids,
                recognition::summarize_confirmation_with_comparison).is_err(){
                verified["_recognitionLearningPending"]=Value::Bool(true);
            }
        }
        Ok(verified)
    }
    // The egui intake is a local autosaved draft, NOT a separate
    // operational working-order write. The old opt-in bridge was not part
    // of the approved intake workflow; keep it disabled even if an older
    // launcher still sets BANDO_EGUI_ENABLE_WORKING_COMMIT=1.
    #[cfg(test)]
    fn working_commit_enabled(&self) -> bool { false }
    #[cfg(test)]
    fn commit_working_reception(&self, _request: Value) -> Result<Value,String> {
        Err("egui에서 별도 운영 작업본 저장은 지원하지 않습니다.".into())
    }

    fn load_working_source(&self) -> Result<WorkingSource, String> {
        PreviewStore::load_initialized_source()
    }

    fn save_working_source(&self, source: &WorkingSource) -> Result<u64, String> {
        PreviewStore::save_initialized_source(source,None,&[])
    }
    fn save_working_source_with_images(&self,source:&WorkingSource,deleted:Option<&str>,
        images:&[(String,crate::folder_image_inbox::Candidate)])->Result<u64,String>{
        PreviewStore::save_initialized_source(source,deleted,images)
    }

    fn render_automatic_preview(&self,payload:Value)->Result<Value,String>{
        static CACHE:std::sync::OnceLock<std::sync::Mutex<output::AutomaticPreviewCache>>=
            std::sync::OnceLock::new();
        let cache=CACHE.get_or_init(||std::sync::Mutex::new(
            output::AutomaticPreviewCache::default()));
        match cache.try_lock(){
            Ok(mut cache)=>cache.preview(&payload),
            Err(_)=>self.execute(ReadOperation::RenderAutomaticMessage,payload)
        }
    }

    fn calculate_reception_edit_quote(&self,payload:Value)->Result<Value,String>{
        static CACHE:std::sync::OnceLock<std::sync::Mutex<rules::ReceptionEditQuoteCache>>=
            std::sync::OnceLock::new();
        let cache=CACHE.get_or_init(||std::sync::Mutex::new(
            rules::ReceptionEditQuoteCache::default()));
        // Avoid making independent worker requests wait for this cache.
        match cache.try_lock(){
            Ok(mut cache)=>cache.quote(&payload),
            Err(_)=>self.execute(ReadOperation::CalculateReceptionQuote,payload)
        }
    }

    fn execute(&self, operation: ReadOperation, payload: Value) -> Result<Value, String> {
        match operation {
            ReadOperation::AnalyzeOrder => {
                let evidence=payload.get("raw").and_then(Value::as_str)
                    .and_then(crate::address_service::official_source_evidence);
                analyze_local_order(payload,evidence,false)
            }
            ReadOperation::ResolveRetailUnitPrice
            | ReadOperation::ResolveRemoteDeliveryArea
            | ReadOperation::NewReception
            | ReadOperation::MergeReceptionAnalysis
            | ReadOperation::ChangeOrderClient
            | ReadOperation::CalculateReceptionQuote
            | ReadOperation::ManualClassification
            | ReadOperation::PreviewWorkflow
            | ReadOperation::PreviewOrder
            | ReadOperation::OrderIssuesWithActions
            | ReadOperation::ApplyIssueAction
            | ReadOperation::ReadShipments
            | ReadOperation::ListOrderHistoryView
            | ReadOperation::ListOrderHistory
            | ReadOperation::ShippingManagerView
            | ReadOperation::ProductFreightView
            | ReadOperation::DefaultProductRule
            | ReadOperation::ValidateAutomaticTemplates
            | ReadOperation::ValidateProvisionalProductNotices => {
                rules::execute(operation.operation(), payload)
            }
            ReadOperation::AutoMatchReceptionClient
            | ReadOperation::ReceptionClientCandidates => {
                native_title_clients::execute(operation.operation(), &payload)
            }
            ReadOperation::ClientCandidates => {
                crate::catalog_query_bridge::client_candidates(&payload)
            }
            ReadOperation::SearchProductsWithUrls => {
                crate::catalog_query_bridge::search_products(&payload)
            }
            ReadOperation::ReviewProductRecommendations => {
                crate::catalog_query_bridge::review_product_recommendations(&payload)
            }
            ReadOperation::ManagementProducts => {
                crate::catalog_query_bridge::management_products(&payload)
            }
            ReadOperation::RenderAutomaticMessage | ReadOperation::RenderAutomaticRequest | ReadOperation::DecorateAutomaticCopy
            | ReadOperation::PrepareSettlement => {
                output::execute(operation.operation(),payload)
            }
        }
    }
}

fn learning_lifecycle_order_ids(state:&Value,args:&Value)->Vec<String>{
    let mut ids=std::collections::BTreeSet::new();
    if let Some(id)=args["draft"]["id"].as_str(){ids.insert(id.to_owned());}
    for ship in state["workflow"]["shipments"].as_array().into_iter().flatten(){
        if args["groupId"].as_str().is_some_and(|id|ship["groupId"].as_str()==Some(id))
            ||args["shipmentId"].as_str().is_some_and(|id|ship["id"].as_str()==Some(id)){
            if let Some(id)=ship["orderId"].as_str(){ids.insert(id.to_owned());}
        }
    }
    ids.into_iter().collect()
}

/// Build exactly the explicitly selected backend. Invalid remote config is an
/// error, not permission to fall back and silently process locally.
/// Internal, local-only candidate feed. Do not call during interactive
/// recognition; L06/L07 will decide which evidence becomes a rule.
pub(crate) fn read_recognition_correction_page(query:&Value)->Result<Value,String>{
    let mode=std::env::var("BANDO_HUB_GATEWAY").unwrap_or_else(|_|"local".into());
    if !mode.trim().eq_ignore_ascii_case("local"){
        return Err("분류 학습 감사 조회는 로컬 접수 DB에서만 지원합니다.".into());
    }
    let page=PreviewStore::read_reception_audit_page(query)?;
    let events=page["events"].as_array().ok_or("감사 조회 결과 오류")?;
    let mut candidates=Vec::new();
    let mut legacy=0usize;
    for event in events{
        let extracted=recognition::execute("extract_correction_candidates",event.clone())?;
        if extracted["legacyContext"]==true{legacy+=1;}
        let rows=extracted["candidates"].as_array().ok_or("정정 후보 결과 오류")?;
        for candidate in rows{
            if query["targetField"].as_str().is_some_and(|field|
                candidate["target"]["field"].as_str()!=Some(field)){continue;}
            if query["productId"].as_str().is_some_and(|id|
                candidate["productId"].as_str()!=Some(id)){continue;}
            if query["kind"].as_str().is_some_and(|kind|
                candidate["kind"].as_str()!=Some(kind)){continue;}
            candidates.push(candidate.clone());
        }
    }
    Ok(serde_json::json!({"eventCount":events.len(),"legacyEventCount":legacy,
        "candidates":candidates,"nextCursor":page["nextCursor"]}))
}

// One event-driven consumer of the durable context notifications, not a
// general scheduler. No fit holds the contribution write lock or blocks UI.
static FIT_RUNNING:std::sync::atomic::AtomicBool=std::sync::atomic::AtomicBool::new(false);
static FIT_REQUESTED:std::sync::atomic::AtomicBool=std::sync::atomic::AtomicBool::new(false);
fn request_learning_review(){
    if !crate::license_access::allowed(){return;}
    use std::sync::atomic::Ordering::SeqCst;
    FIT_REQUESTED.store(true,SeqCst);
    if FIT_RUNNING.swap(true,SeqCst){return;}
    if std::thread::Builder::new().name("recognition-fit-review".into()).spawn(||loop{
        FIT_REQUESTED.store(false,SeqCst);
        if let Ok((mut conn,business,scope,_owner,pending))=PreviewStore::pending_fit_reviews(){
            // Group only the shared source preparation, never the fits.
            let mut groups=std::collections::BTreeMap::<String,Vec<(String,i64,Value)>>::new();
            for (key,generation) in pending{
                let Ok(context)=serde_json::from_str::<Value>(&key)else{continue;};
                if context["task"]!="type"||!context["feature"].is_null(){continue;}
                groups.entry(context["pattern"].to_string()).or_default().push((key,generation,context));
            }
            for mut contexts in groups.into_values(){
                use crate::preview_store::{fit_scope_contains,fit_audit_affects};
                let planned=contexts.iter().map(|(_,_,context)|context["client"].as_str().map(str::to_owned))
                    .collect::<std::collections::BTreeSet<_>>();
                let prepared=(||->Result<_,String>{
                    let version=PreviewStore::fit_source_version(&conn)?;
                    let state=crate::business_state::load()?;
                    let query=serde_json::json!({"pattern":contexts[0].2["pattern"],"task":"type","initialReview":true});
                    let (sources,early)=prepare_learning_sources(&query,&state,&planned)?;
                    Ok((state,query,sources,early,version))
                })();
                let Ok((state,query,sources,mut early,version))=prepared else{
                    eprintln!("recognition fit review preparation deferred");continue;
                };
                let Some(revision)=state["revision"].as_u64()else{continue;};
                // Finish known source-bound diagnostics before any fallible
                // catalog, audit or common comparison preparation.
                if !early.is_empty(){
                    let empty_request=Value::Null;
                    let mut inputs=crate::preview_store::FitReviewInputs::new(&empty_request,&scope,version,
                        early.keys().cloned().collect(),Default::default());
                    contexts.retain(|(key,generation,context)|{
                        let client=context["client"].as_str();
                        let Some(result)=early.remove(&client.map(str::to_owned))else{return true;};
                        let stored=(||->Result<(),String>{
                            verify_learning_revision(&business,revision)?;
                            inputs.begin(&conn,client)?;
                            inputs.finish(&mut conn,&business,key,*generation,&result)
                        })();
                        inputs.end(client);
                        if stored.is_err(){eprintln!("recognition fit review insufficient-source diagnostic deferred");}
                        false
                    });
                }
                if contexts.is_empty(){continue;}
                let Ok((mut request,mut coverage,failed_audits))=
                    prepare_learning_review(&query,&business,&state,sources,Some(&conn)) else{
                    eprintln!("recognition fit review preparation deferred");continue;
                };
                // A known audit failure keeps its pending generation, not
                // a slot in the actual common comparison consumers.
                contexts.retain(|(_,_,context)|{
                    let client=context["client"].as_str();
                    if fit_audit_affects(&failed_audits,client){
                        eprintln!("recognition fit review deferred: related invalid audit evidence");
                        return false;
                    }
                    true
                });
                if contexts.is_empty(){continue;}
                let remaining=contexts.iter().map(|(_,_,context)|context["client"].as_str().map(str::to_owned))
                    .collect::<std::collections::BTreeSet<_>>();
                let count=remaining.len();
                // Do not produce comparisons for a source whose only
                // potential consumers have already been deferred.
                if let Some(orders)=request.get_mut("orders").and_then(Value::as_array_mut){
                    let before=orders.len();
                    orders.retain(|entry|fit_scope_contains(&remaining,fit_snapshot_client_id(&entry["sourceOrder"])));
                    if orders.len()!=before{
                        coverage["retainedOrders"]=serde_json::json!(orders.len());
                        let used=orders.iter().filter_map(|entry|entry["sourceOrder"]["confirmationSnapshot"]
                            ["recognitionBaseline"]["initialAnalysis"]["recognitionContext"]["catalogInputDigest"]
                            .as_str().map(str::to_owned)).collect::<std::collections::BTreeSet<_>>();
                        if let Some(catalogs)=request.get_mut("frozenCatalogs").and_then(Value::as_object_mut){
                            catalogs.retain(|digest,_|used.contains(digest));
                        }
                    }
                }
                let inputs=crate::preview_store::FitReviewInputs::new(&request,&scope,version,remaining,failed_audits);
                let mut shared=if count>1{
                    match recognition::prepare_initial_fit_review(&request){
                        Ok(value)=>Some(value),Err(_)=>{eprintln!("recognition fit review verification deferred");continue;}
                    }
                }else{None};
                let inputs=std::cell::RefCell::new((&mut conn,inputs));
                for (index,(key,generation,context)) in contexts.into_iter().enumerate(){
                    let client=context["client"].as_str();
                    let result=(||->Result<(),String>{
                        verify_learning_revision(&business,revision)?;
                        let consumed_holdouts={
                            let (conn,source)=&mut *inputs.borrow_mut();
                            source.begin(conn,client)?;
                            // Include reservations written by preceding contexts.
                            PreviewStore::consumed_fit_holdouts(conn,&scope)?
                        };
                        let query=serde_json::json!({"task":"type","clientId":context["client"]});
                        let mut review=recognition::fit_confirmed_profiles_bound(&request,shared.as_mut(),&query,index+1==count,&consumed_holdouts,
                            |orders,key|{
                                let (conn,source)=&mut *inputs.borrow_mut();
                                source.read(conn,orders,key)
                            },
                            |input,holdout,consume|{
                                verify_learning_revision(&business,revision)?;
                                let (conn,source)=&mut *inputs.borrow_mut();
                                source.reserve(conn,&key,generation,input,holdout,consume)
                            },|pattern,client|PreviewStore::stored_type_profiles(pattern,client,true))?;
                        verify_learning_revision(&business,revision)?;
                        review.report["inputCoverage"]=coverage.clone();
                        let (conn,source)=&mut *inputs.borrow_mut();
                        source.finish_bound(conn,&business,&key,generation,&review)
                    })();
                    inputs.borrow_mut().1.end(client);
                    if let Err(error)=result{
                        if error=="적합 준비 감사 증거 오류: 검토 보류"{
                            eprintln!("recognition fit review deferred: related invalid audit evidence");
                        }else{eprintln!("recognition fit review deferred");}
                    }
                }
            }
        }
        FIT_RUNNING.store(false,SeqCst);
        if !FIT_REQUESTED.load(SeqCst)||FIT_RUNNING.swap(true,SeqCst){break;}
    }).is_err(){
        FIT_RUNNING.store(false,SeqCst);
        eprintln!("recognition fit review worker unavailable");
    }
}

// Only the single-test child uses this join boundary. The real worker
// still owns its thread, pending query, lock and storage transactions.
#[cfg(test)]
pub(crate) fn run_learning_worker_for_test(){
    use std::sync::atomic::Ordering::SeqCst;
    request_learning_review();
    let deadline=std::time::Instant::now()+std::time::Duration::from_secs(600);
    while FIT_RUNNING.load(SeqCst){
        assert!(std::time::Instant::now()<deadline,"native learning worker did not finish");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

// Startup and license reauthentication share one recovery consumer. A queued
// request is tied to its own valid generation; renewal within that generation
// cannot duplicate a scan. A newer grant supersedes only the queued request,
// not the in-flight connection's permit.
struct LearningRecovery {
    running:bool,
    last_requested:Option<u64>,
    pending:Option<crate::license_access::WritePermit>,
}
static LEARNING_RECOVERY:std::sync::Mutex<LearningRecovery>=std::sync::Mutex::new(
    LearningRecovery{running:false,last_requested:None,pending:None});
pub(crate) fn request_learning_recovery()->bool{
    if std::env::var("BANDO_HUB_GATEWAY").is_ok_and(|mode|!mode.trim().eq_ignore_ascii_case("local")){
        return false;
    }
    let Ok(permit)=crate::license_access::permit()else{return false;};
    if crate::business_state::authorized_business_write_path().is_err(){return false;}
    let Ok(mut recovery)=LEARNING_RECOVERY.lock()else{return false;};
    if recovery.last_requested==Some(permit.generation()){return false;}
    recovery.last_requested=Some(permit.generation());
    recovery.pending=Some(permit);
    if recovery.running{return true;}
    recovery.running=true;
    if std::thread::Builder::new().name("recognition-learning-recovery".into()).spawn(||loop{
        let permit={
            let Ok(mut recovery)=LEARNING_RECOVERY.lock()else{return;};
            match recovery.pending.take(){
                Some(permit)=>permit,
                None=>{recovery.running=false;return;}
            }
        };
        if permit.validate().is_err(){continue;}
        let result=crate::business_state::load().and_then(|state|
            PreviewStore::recover_learning(&state,permit.clone(),|order|
                recognition::execute("summarize_learning_confirmation",order.clone())));
        if result.is_err(){eprintln!("recognition learning recovery deferred");}
        // Committed review notices must survive unrelated recovery errors,
        // but an obsolete grant must never launch their write consumer.
        if permit.validate().is_ok(){request_learning_review();}
    }).is_err(){
        recovery.running=false;
        recovery.last_requested=None;
        recovery.pending=None;
        eprintln!("recognition learning recovery worker unavailable");
        return false;
    }
    true
}

#[cfg(test)]
pub(crate) fn wait_for_learning_recovery_for_test(){
    use std::sync::atomic::Ordering::SeqCst;
    let deadline=std::time::Instant::now()+std::time::Duration::from_secs(120);
    while LEARNING_RECOVERY.lock().unwrap().running||FIT_RUNNING.load(SeqCst){
        assert!(std::time::Instant::now()<deadline,"native learning recovery did not finish");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

pub fn from_environment() -> Result<Arc<dyn BandoGateway>, String> {
    let mode = std::env::var("BANDO_HUB_GATEWAY")
        .unwrap_or_else(|_| "local".to_owned());
    match mode.trim().to_ascii_lowercase().as_str() {
        "local" => {
            // Fail early if the isolated DB cannot be initialized or opened.
            // Never attempt to recover by opening a Tauri/production DB.
            PreviewStore::initialize()?;
            // Failure cannot prevent the reception workspace opening.
            // A restricted startup defers reconciliation to reauthentication.
            request_learning_recovery();
            Ok(Arc::new(LocalGateway))
        },
        #[cfg(debug_assertions)]
        "http" => Ok(Arc::new(crate::http_gateway::HttpGateway::from_environment()?)),
        #[cfg(not(debug_assertions))]
        "http" => Err("운영 배포본에서는 HTTP 연결을 지원하지 않습니다. 로컬 실행을 사용하세요.".into()),
        _ => Err("BANDO_HUB_GATEWAY는 local 또는 http여야 합니다.".into()),
    }
}


#[cfg(test)]
mod shipping_gateway_direct_roundtrip_tests {
    use super::{BandoGateway,LocalGateway};
    use serde_json::{json,Value};

    /// Real LocalGateway -> shared Rust shipping service -> v2 SQLite ->
    /// read-only egui re-query. No helper EXE, GUI, or mocked persistence.
    /// An explicitly created isolated test database is mandatory.
    #[test]
    fn shipping_gateway_direct_roundtrip() {
        let db=std::env::var_os("BANDO_EGUI_BUSINESS_DB")
            .expect("test fixture DB is explicitly required");
        assert_eq!(
            std::path::Path::new(&db).file_name().and_then(|x|x.to_str()),
            Some("bando-freight-gateway-e2e.sqlite"),
            "refuse to run against any operational DB"
        );
        assert!(std::path::Path::new(&db).is_file());

        let api=LocalGateway;
        assert!(api.shipping_write_enabled(),"native freight bridge must be enabled");
        let before=api.load_business_state().expect("egui reads initial native v2 state");
        let revision=before["revision"].as_u64().unwrap();
        let groups=before["shipping"]["groups"].as_array().unwrap();
        let group=groups.iter().find(|g|g["name"]=="격리 전체 경로 검증")
            .expect("real Rust shipping fixture group");
        let group_id=group["id"].as_str().unwrap().to_owned();
        let previous=group["current"].clone();
        let original_products=before["products"].clone();
        let original_orders=before["orders"].clone();
        let original_clients=before["clients"].clone();
        let staff_price=original_products[0]["variants"][0]["retail"].clone();
        assert!(!original_products[1]["deletedAt"].is_null(),
            "staff deletion marker must already exist in the fixture");
        let mut rule=previous.clone();
        rule["maxBundle"]=json!(2);
        rule["perItem"]=Value::Null;
        rule["fees"]=json!({"1":4321,"2":5678});
        rule["notes"]=json!("Rust 직접 호출 운임 검증");
        let update=json!({"groupId":group_id,"rule":rule});
        let response=api.mutate_shipping(revision,"save_group_rule",update.clone())
            .expect("egui Gateway calls native storage directly and reloads DB");
        assert_eq!(response["state"]["revision"],json!(revision+1));
        assert!(response["projection"]["productViews"].is_object());
        let after=api.load_business_state()
            .expect("read-only egui reload after direct Rust commit");
        assert_eq!(response["state"],after,
            "gateway response must match authoritative persisted snapshot");
        assert_eq!(after["products"],original_products,
            "product edits/deletions must not change during shipping write");
        assert_eq!(after["orders"],original_orders);
        assert_eq!(after["clients"],original_clients);
        assert_eq!(after["products"][0]["variants"][0]["retail"],staff_price);
        assert!(!after["products"][1]["deletedAt"].is_null());
        let saved=after["shipping"]["groups"].as_array().unwrap()
            .iter().find(|g|g["id"]==group_id).unwrap();
        assert_eq!(saved["current"]["fees"]["1"],json!(4321));
        assert_eq!(saved["current"]["fees"]["2"],json!(5678));
        assert_eq!(saved["history"].as_array().unwrap().last(),Some(&previous));
        let stale=api.mutate_shipping(revision,"save_group_rule",update.clone())
            .expect_err("stale revision must be rejected by real storage");
        assert!(stale.contains("다른 작업에서 데이터가 수정되었습니다."),"{stale}");
        assert_eq!(api.load_business_state().unwrap(),after,
            "rejected stale write must leave DB unchanged");
        let invalid=api.mutate_shipping(revision+1,"unknown_shipping_action",json!({}))
            .expect_err("unknown command must be rejected by native Rust");
        assert!(invalid.contains("허용되지 않은 운임 변경 명령"),"{invalid}");
        assert_eq!(api.load_business_state().unwrap(),after);
        std::env::set_var("BANDO_EGUI_ENABLE_SHIPPING_WRITE","0");
        assert!(api.shipping_write_enabled());
        std::env::remove_var("BANDO_EGUI_ENABLE_SHIPPING_WRITE");
        std::env::set_var("BANDO_EGUI_CLIENT_INDEX","isolated-invalid-index.json");
        assert!(!api.shipping_write_enabled());
        let disabled=api.mutate_shipping(revision+1,"save_group_rule",update)
            .expect_err("unauthorized connection must not write");
        std::env::remove_var("BANDO_EGUI_CLIENT_INDEX");
        assert!(disabled.contains("JSON 인덱스"),"{disabled}");
        assert_eq!(api.load_business_state().unwrap(),after);
        // The CI runner owns and disposes of this dedicated test DB. Do not
        // delete any operational file or write to a non-isolated path.
    }
}

#[cfg(test)]
mod reception_metadata_tests {
    use super::*;
    #[test]
    fn reception_review_uses_same_current_policy_as_intake_and_preserves_legacy_validation(){
        use serde_json::json;
        let mut full=json!({
            "clients":[{"id":"c","name":"가상 거래처","defaultBusinessId":"other"}],
            "products":[{"id":"p","name":"가상 상품","variants":[{"id":"v"}],"salesChannelIds":[]}],
            "settings":{"legacySalesRoutesMigrated":true,
                "businessProfiles":[{"id":"b","name":"가상 사업자","active":true}],
                "salesChannels":[
                    {"id":"agency","name":"대리발송","businessId":"b","platform":"발주서 접수",
                        "active":true,"showInReception":true,
                        "policy":{"version":2,"transactionType":"B2B","fulfillmentMethod":"PARCEL_QUICK",
                            "pricing":"CLIENT_TIER","sender":"RECOGNIZED_CLIENT","freight":"DELIVERY_GROUP",
                            "vat":{"enabled":false,"rateBps":1000}}},
                    {"id":"dealer","name":"대리점 납품","businessId":"b","platform":"발주서 접수",
                        "active":true,"showInReception":true,"senderId":"registered-sender",
                        "policy":{"version":2,"transactionType":"B2B","fulfillmentMethod":"PARCEL_QUICK",
                            "pricing":"CLIENT_TIER","sender":"REGISTERED_SENDER","freight":"DELIVERY_GROUP",
                            "vat":{"enabled":false,"rateBps":1000}}},
                    {"id":"retail","name":"직접발송","businessId":"b","platform":"오프라인",
                        "active":true,"showInReception":true,
                        "policy":{"version":2,"transactionType":"B2C","fulfillmentMethod":"PICKUP",
                            "pricing":"RETAIL_PRICE","sender":null,"freight":null,
                            "vat":{"enabled":true,"rateBps":1000}}}
                ]}
        });
        let catalog=reception_review_catalog_projection(&full,Some("c")).unwrap();
        let intake=json!({"settings":directory_metadata(&full["settings"])});
        assert_eq!(catalog["settings"]["salesChannels"],intake["settings"]["salesChannels"]);
        assert!(catalog["clients"][0].get("defaultBusinessId").is_none());
        let intake_catalog=reception_catalog_projection(&full).unwrap();
        assert!(intake_catalog["clients"][0].get("defaultBusinessId").is_none());
        let review=|state:&Value,order:&Value|{
            rules::execute("order_issues_with_actions",json!({"state":state,"order":order})).unwrap()
        };
        let directory_issue=|result:&Value|result["issues"].as_array().unwrap().iter()
            .find(|issue|issue["kind"]=="SALES_DIRECTORY").cloned();
        let routes=crate::intake_routes(&intake);
        for (index,(id,kind)) in [("agency","AGENCY"),("dealer","DEALER"),("retail","RETAIL")].into_iter().enumerate(){
            let route=routes.iter().find(|route|route.directory.1==id).expect("registered intake button");
            assert_eq!(route.kind.as_str(),kind);
            let (business,channel)=&route.directory;
            let mut order=json!({"id":"o","orderType":kind,"businessId":business,"salesChannelId":channel,
                "clientId":if kind=="RETAIL"{""}else{"c"},"recipients":[{"id":"r","name":"가상 수취인",
                    "address":"서울특별시 중구 세종대로 1","phone":"02-1234-5678",
                    "items":[{"id":"i","name":"가상 상품","productId":"p","variantId":"v",
                        "quantity":1,"quantityConfirmed":true,"unitPrice":1000}]}]});
            if kind=="RETAIL"{order["directShipmentVersion"]=json!(1);}
            let mut resolved=order.clone();
            assert_eq!(rules::resolve_reception_sales_channel(&catalog,&mut resolved,&catalog["clients"][0]).unwrap()["status"],"MANUAL");
            assert!(directory_issue(&review(&catalog,&order)).is_none(),"{id}");
            // An inactive selected current route must still fail review.
            let mut invalid=catalog.clone();
            invalid["settings"]["salesChannels"][index]["active"]=json!(false);
            assert_eq!(directory_issue(&review(&invalid,&order)).unwrap()["title"],"판매 경로 확인 필요");
            if id=="agency"{
                // Reproduce the original production projection's lost policy.
                let mut lossy=catalog.clone();
                for row in lossy["settings"]["salesChannels"].as_array_mut().unwrap(){
                    row.as_object_mut().unwrap().remove("policy");
                }
                assert_eq!(directory_issue(&review(&lossy,&order)).unwrap()["title"],"B2B 판매 경로 등록 필요");
                // A real missing legacy B2B directory must still be reported.
                order.as_object_mut().unwrap().remove("salesChannelId");
                order.as_object_mut().unwrap().remove("businessId");
                assert_eq!(directory_issue(&review(&catalog,&order)).unwrap()["title"],"B2B 판매 경로 등록 필요");
                // Historical product-based attribution still works when present.
                full["settings"]["salesChannels"].as_array_mut().unwrap().push(json!({
                    "id":"legacy","name":"가상 기존 B2B","businessId":"b","platform":"B2B 접수","active":true
                }));
                full["products"][0]["salesChannelIds"]=json!(["legacy"]);
                let legacy=reception_review_catalog_projection(&full,Some("c")).unwrap();
                assert!(directory_issue(&review(&legacy,&order)).is_none());
            }
        }
    }

    #[test]
    fn unchanged_revision_skips_client_and_setting_projection(){
        let conn=rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE core_schema(key TEXT,version INTEGER); INSERT INTO core_schema VALUES('business-core',2); CREATE TABLE app_state(id INTEGER,payload TEXT); INSERT INTO app_state VALUES(1,'{\"revision\":7,\"settings\":{}}');").unwrap();
        let (revision,metadata)=read_reception_metadata(&conn,Some(7)).unwrap();
        assert_eq!(revision,Some(7)); assert!(metadata.is_none());
        // There is deliberately no core_clients table in this fixture.
        assert!(read_reception_metadata(&conn,Some(6)).is_err());
        conn.execute_batch("CREATE TABLE core_clients(id TEXT,position INTEGER,payload TEXT); INSERT INTO core_clients VALUES('c',0,'{\"id\":\"c\",\"name\":\"가상 거래처\"}');").unwrap();
        let (_,metadata)=read_reception_metadata(&conn,None).unwrap();
        let metadata=metadata.unwrap();
        assert_eq!(metadata.inbox.unwrap(),None);
        assert_eq!(metadata.clients.unwrap()[0]["id"],"c");
        conn.execute("UPDATE app_state SET payload=?1 WHERE id=1",[serde_json::json!({"revision":8,"settings":{"orderImageInboxDirectory":"  inbox  "}}).to_string()]).unwrap();
        let (revision,metadata)=read_reception_metadata(&conn,Some(7)).unwrap();
        assert_eq!(revision,Some(8));
        assert_eq!(metadata.unwrap().inbox.unwrap().as_deref(),Some("inbox"));
        assert!(read_reception_metadata(&conn,Some(8)).unwrap().1.is_none());
    }
}
