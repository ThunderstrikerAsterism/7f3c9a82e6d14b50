//! Standalone server, intentionally not linked to the ERP or its database.
#[path = "../../../egui-app/src/private_storage.rs"]
mod private_storage;
pub mod protocol;
pub mod store;
use axum::{
    extract::{DefaultBodyLimit, State},
    http::StatusCode,
    routing::post,
    Json, Router,
};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex, TryLockError};
use store::Store;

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
        | "server_busy_retryable"
        | "server_store_poisoned"
        | "server_worker_outcome_unknown"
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
    _stage: &'static str,
    task: impl FnOnce(&mut Store) -> Result<T, &'static str> + Send + 'static,
) -> Result<Json<T>, HttpError> {
    tokio::task::spawn_blocking(move || {
        let mut store = state.try_lock().map_err(|failure| {
            let code = match failure {
                TryLockError::WouldBlock => "server_busy_retryable",
                TryLockError::Poisoned(_) => "server_store_poisoned",
            };
            error(code)
        })?;
        task(&mut store).map(Json).map_err(error)
    })
    .await
    .map_err(|_| error("server_worker_outcome_unknown"))?
}
async fn challenge(
    State(state): State<Shared>,
    Json(request): Json<protocol::ChallengeRequest>,
) -> Result<Json<protocol::ChallengeResponse>, HttpError> {
    if request.operation == protocol::Operation::Register { return Err(error("retired_registration")); }
    work(state, "challenge", move |store| store.challenge(request, store::now()?)).await
}
async fn prove(
    State(state): State<Shared>,
    Json(request): Json<protocol::ProofRequest>,
) -> Result<Json<protocol::SignedGrant>, HttpError> {
    if request.operation == protocol::Operation::Register { return Err(error("retired_registration")); }
    work(state, "prove", move |store| store.prove(request, store::now()?)).await
}
pub fn router(store: Store) -> Router {
    Router::new()
        .route("/v1/challenge", post(challenge))
        .route("/v1/prove", post(prove))
        .layer(DefaultBodyLimit::max(4096))
        .with_state(Arc::new(Mutex::new(store)))
}

#[cfg(test)]
mod worker_tests {
    use super::*;

    fn assert_error<T>(result: Result<Json<T>, HttpError>, expected: &str) {
        let (status, Json(body)) = result.err().expect("expected worker error");
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(body, json!({"error": expected}));
    }

    #[tokio::test]
    async fn only_pre_execution_lock_contention_is_retryable() {
        let path = std::env::temp_dir().join(format!(
            "asterism-license-test-{}", uuid::Uuid::new_v4()
        ));
        let state = Arc::new(Mutex::new(Store::init(&path).unwrap()));
        let (held_tx, held_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let locked = Arc::clone(&state);
        let holder = std::thread::spawn(move || {
            let _guard = locked.lock().unwrap();
            held_tx.send(()).unwrap();
            release_rx.recv().unwrap();
        });
        held_rx.recv().unwrap();
        let busy = work(Arc::clone(&state), "test", |_| -> Result<(), &'static str> {
            panic!("busy task must not execute")
        }).await;
        release_tx.send(()).unwrap();
        holder.join().unwrap();
        assert_error(busy, "server_busy_retryable");
        assert!(state.lock().unwrap().customers().unwrap().is_empty());

        // A worker can commit before panicking: joining it cannot establish
        // that the request was free of effects, even though there was no receipt.
        let unknown = work(Arc::clone(&state), "test", |store| -> Result<(), &'static str> {
            store.create_customer("test-outcome", 1)?;
            panic!("synthetic failure after committed operation")
        }).await;
        assert_error(unknown, "server_worker_outcome_unknown");
        let poisoned = work(Arc::clone(&state), "test", |_| -> Result<(), &'static str> {
            panic!("poisoned store task must not execute")
        }).await;
        assert_error(poisoned, "server_store_poisoned");
        {
            let guard = state.lock().err().expect("store should stay poisoned").into_inner();
            assert_eq!(guard.customers().unwrap().len(), 1);
        }
        drop(state);
        {
            let reopened = Store::open(&path).unwrap();
            assert_eq!(reopened.customers().unwrap().len(), 1);
        }
        assert_error::<()>(Err(error("server_busy")), "server_busy");
        let _ = std::fs::remove_dir_all(path);
    }
}
