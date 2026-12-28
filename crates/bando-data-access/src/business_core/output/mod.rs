//! TSBH output-domain business core.
//! JSON is deliberately kept compatible with the preexisting State snapshots.
mod export;
mod export_history;
mod messages;
mod automatic_request;
mod automatic_full;
pub(crate) use automatic_full::{AutomaticPreviewCache,format_automatic_greeting_for_display,resolve_automatic_greeting};
mod settlement;
#[path="../business_scope.rs"]
mod business_scope;
mod corrections;
mod factory_review;

use serde_json::Value;

/// Adapter boundary for Tauri and the isolated Rust test crate.
/// Export preparation is read-only: file serialization and the subsequent
/// native Save As / SQLite transaction are separate operations.
pub fn execute(operation: &str, payload: Value) -> Result<Value, String> {
    match operation {
        "prepare_factory_export" => export::prepare(
            payload.get("state").unwrap_or(&Value::Null),
            payload.get("ids").unwrap_or(&Value::Null),
            "FACTORY",
        ),
        "prepare_store_export" => export::prepare(
            payload.get("state").unwrap_or(&Value::Null),
            payload.get("ids").unwrap_or(&Value::Null),
            "STORE",
        ),
        "prepare_dispatch_export" => export::prepare(
            payload.get("state").unwrap_or(&Value::Null),
            payload.get("ids").unwrap_or(&Value::Null),
            payload.get("origin").and_then(Value::as_str).filter(|id|!id.is_empty())
                .ok_or("출고지를 선택하세요.")?,
        ),
        "review_export_sender" => export::sender_review(
            payload.get("state").unwrap_or(&Value::Null),
            payload.get("ids").unwrap_or(&Value::Null),
        ),
        "finalize_export" => export_history::finalize(&payload),
        "render_messages" => messages::execute(&payload),
        "render_automatic_request" => automatic_request::execute(&payload),
        "render_automatic_message" => automatic_full::execute(&payload),
        "render_payment_notice" => automatic_full::payment_notice(&payload),
        "render_correction_summaries" => corrections::summaries(&payload),
        "project_factory_reply_review" => factory_review::project(&payload),
        "decorate_automatic_copy" => automatic_full::decorate_copy(&payload),
        "payment_copy_status" => automatic_full::execute(&payload),
        "prepare_settlement" => {
            let scope=business_scope::Scope::from_payload(&payload)?;
            let state=payload.get("state").unwrap_or(&Value::Null);
            let date=payload.get("date").and_then(Value::as_str).unwrap_or("");
            let history=payload.get("historyRows").unwrap_or(&Value::Null);
            if scope.active(){settlement::prepare_scoped(state,date,history,scope)}
            else{settlement::prepare(state,date,history)}
        },
        _ => Err(format!("지원하지 않는 출력 업무입니다: {}", operation)),
    }
}
