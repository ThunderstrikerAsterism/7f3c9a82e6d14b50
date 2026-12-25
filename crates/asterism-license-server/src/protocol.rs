//! LIC-02 wire contract. No ERP data or server-private key in a grant.
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use ring::{
    digest,
    rand::{SecureRandom, SystemRandom},
    signature::{Ed25519KeyPair, KeyPair, UnparsedPublicKey, ED25519},
};
use serde::{Deserialize, Serialize};

pub const VERSION: u32 = 1;
pub const GRACE_SECONDS: i64 = 7 * 86400;
pub const CHALLENGE_SECONDS: i64 = 300;
pub const BASE: &str = "base";

pub fn encode(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}
pub fn decode_exact(value: &str, length: usize) -> Result<Vec<u8>, &'static str> {
    if value.len() > 256 {
        return Err("invalid_encoding");
    }
    let bytes = URL_SAFE_NO_PAD
        .decode(value)
        .map_err(|_| "invalid_encoding")?;
    if bytes.len() != length || encode(&bytes) != value {
        return Err("invalid_encoding");
    }
    Ok(bytes)
}
pub fn random_token() -> Result<String, &'static str> {
    let mut bytes = [0u8; 32];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| "random_unavailable")?;
    Ok(encode(&bytes))
}
pub fn hash(bytes: &[u8]) -> String {
    encode(digest::digest(&digest::SHA256, bytes).as_ref())
}
pub fn token_digest(token: &str) -> Result<String, &'static str> {
    Ok(hash(&decode_exact(token, 32)?))
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Operation {
    Register,
    RegisterCustomer,
    Renew,
    Release,
}
impl Operation {
    pub fn label(self) -> &'static str {
        match self {
            Self::Register => "register",
            Self::RegisterCustomer => "register_customer",
            Self::Renew => "renew",
            Self::Release => "release",
        }
    }
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ChallengeRequest {
    pub operation: Operation,
    pub public_key: String,
}
#[derive(Deserialize, Serialize)]
pub struct ChallengeResponse {
    pub nonce: String,
    pub expires_at: i64,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ProofRequest {
    pub operation: Operation,
    pub public_key: String,
    pub nonce: String,
    pub signature: String,
    pub registration_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_name: Option<String>,
}
pub fn proof_message(
    operation: Operation,
    public_key: &str,
    nonce: &str,
    registration_digest: &str,
) -> Vec<u8> {
    format!(
        "asterism-license-proof-v1\n{}\n{}\n{}\n{}",
        operation.label(),
        public_key,
        nonce,
        registration_digest
    )
    .into_bytes()
}
// The name is bound to the device's proof, not accepted as unsigned metadata.
pub fn valid_device_name(name: &str) -> bool {
    !name.is_empty() && name == name.trim() && name.chars().count() <= 64
        && !name.chars().any(char::is_control)
}
pub fn proof_message_named(
    operation: Operation, public_key: &str, nonce: &str, digest: &str, name: Option<&str>,
) -> Vec<u8> {
    let mut message = proof_message(operation, public_key, nonce, digest);
    if let Some(name) = name {
        message.extend_from_slice(b"\n");
        message.extend_from_slice(name.as_bytes());
    }
    message
}
/// Scoped, non-secret recovery state for a previously registered PC.
#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AdminDeviceState {
    Active,
    Revoked,
    ReplacementPending,
    ReplacementRecoverable,
    ReplacementConsumed,
}
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AdminDeviceSummary {
    pub device_id: String,
    pub active: bool,
    pub created_at: i64,
    pub state: AdminDeviceState,
    pub pending_until: Option<i64>,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AdminReplaceRequest {
    pub device_id: String,
    pub registration_digest: String,
}
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct AdminReplacement {
    pub expires_at: i64,
}
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Entitlement {
    pub module: String,
    pub valid_until: i64,
}
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Grant {
    pub version: u32,
    pub key_id: String,
    pub request_nonce: String,
    pub customer_id: String,
    pub device_id: String,
    pub device_key_digest: String,
    pub issued_at: i64,
    pub valid_until: i64,
    pub entitlements: Vec<Entitlement>,
    pub denial: Option<String>,
}
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SignedGrant {
    pub payload: String,
    pub signature: String,
}
pub fn sign_grant(key: &Ed25519KeyPair, grant: &Grant) -> Result<SignedGrant, &'static str> {
    let payload = serde_json::to_vec(grant).map_err(|_| "grant_encoding")?;
    let mut bytes = b"asterism-license-grant-v1\n".to_vec();
    bytes.extend_from_slice(&payload);
    Ok(SignedGrant {
        payload: encode(&payload),
        signature: encode(key.sign(&bytes).as_ref()),
    })
}
/// Authenticate exact signed bytes before interpreting fields. Caller must
/// additionally compare identity, request nonce and local clock/grace policy.
pub fn verify_signed_grant(public_key: &[u8], signed: &SignedGrant) -> Result<Grant, &'static str> {
    if signed.payload.len() > 16384 {
        return Err("grant_too_large");
    }
    let payload = URL_SAFE_NO_PAD
        .decode(&signed.payload)
        .map_err(|_| "grant_encoding")?;
    let signature = decode_exact(&signed.signature, 64)?;
    let mut bytes = b"asterism-license-grant-v1\n".to_vec();
    bytes.extend_from_slice(&payload);
    UnparsedPublicKey::new(&ED25519, public_key)
        .verify(&bytes, &signature)
        .map_err(|_| "invalid_grant_signature")?;
    let grant: Grant = serde_json::from_slice(&payload).map_err(|_| "grant_encoding")?;
    if grant.version != VERSION || grant.key_id != hash(public_key) {
        return Err("invalid_grant_version_or_key");
    }
    Ok(grant)
}
pub fn key_id(key: &Ed25519KeyPair) -> String {
    hash(key.public_key().as_ref())
}
