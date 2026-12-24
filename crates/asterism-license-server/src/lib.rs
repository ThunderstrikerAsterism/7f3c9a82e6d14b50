//! Standalone server, intentionally not linked to the ERP or its database.
#[path = "../../../egui-app/src/private_storage.rs"]
mod private_storage;
pub mod protocol;
pub mod store;
use axum::{
    extract::{DefaultBodyLimit, State},
    http::{header::AUTHORIZATION, HeaderMap, StatusCode},
    routing::post,
    Json, Router,
};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use store::{DeviceSummary, Store};
use zeroize::Zeroizing;

type Shared = Arc<Mutex<Store>>;
type HttpError = (StatusCode, Json<Value>);
fn error(code: &'static str) -> HttpError {
    let status = match code {
        "database_error"
        | "private_storage_error"
        | "server_clock_rollback"
        | "invalid_clock"
        | "random_unavailable"
        | "server_busy"
        | "storage_io_error"
        | "grant_encoding" => StatusCode::SERVICE_UNAVAILABLE,
        "challenge_limit" => StatusCode::TOO_MANY_REQUESTS,
        _ => StatusCode::UNAUTHORIZED,
    };
    // Do not reveal input, paths, token digests, SQL or other customer data.
    (status, Json(json!({"error":code})))
}
async fn work<T: Send + 'static>(
    state: Shared,
    task: impl FnOnce(&mut Store) -> Result<T, &'static str> + Send + 'static,
) -> Result<Json<T>, HttpError> {
    tokio::task::spawn_blocking(move || {
        let mut store = state.try_lock().map_err(|_| error("server_busy"))?;
        task(&mut store).map(Json).map_err(error)
    })
    .await
    .map_err(|_| error("server_busy"))?
}
async fn challenge(
    State(state): State<Shared>,
    Json(request): Json<protocol::ChallengeRequest>,
) -> Result<Json<protocol::ChallengeResponse>, HttpError> {
    work(state, move |store| store.challenge(request, store::now()?)).await
}
async fn prove(
    State(state): State<Shared>,
    Json(request): Json<protocol::ProofRequest>,
) -> Result<Json<protocol::SignedGrant>, HttpError> {
    work(state, move |store| store.prove(request, store::now()?)).await
}
fn admin_credential(headers: &HeaderMap) -> Result<Zeroizing<String>, HttpError> {
    let token = headers
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .filter(|v| v.len() == 43)
        .ok_or_else(|| error("invalid_admin_credential"))?;
    Ok(Zeroizing::new(token.to_owned()))
}
async fn admin_devices(
    State(state): State<Shared>,
    headers: HeaderMap,
) -> Result<Json<Vec<DeviceSummary>>, HttpError> {
    let credential = admin_credential(&headers)?;
    work(state, move |store| {
        store.admin_devices(&credential, store::now()?)
    })
    .await
}
async fn admin_replace(
    State(state): State<Shared>,
    headers: HeaderMap,
    Json(request): Json<protocol::AdminReplaceRequest>,
) -> Result<Json<protocol::AdminReplacement>, HttpError> {
    let credential = admin_credential(&headers)?;
    work(state, move |store| {
        store.admin_replace_device(
            &credential,
            &request.device_id,
            &request.registration_digest,
            store::now()?,
        )
    })
    .await
}
pub fn router(store: Store) -> Router {
    Router::new()
        .route("/v1/challenge", post(challenge))
        .route("/v1/prove", post(prove))
        .route("/v1/customer-admin/devices", post(admin_devices))
        .route("/v1/customer-admin/replace", post(admin_replace))
        .layer(DefaultBodyLimit::max(4096))
        .with_state(Arc::new(Mutex::new(store)))
}
