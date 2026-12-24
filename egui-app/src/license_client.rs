//! LIC-03: isolated client credentials, verification and renewal. No ERP mutations.
#[allow(dead_code)]
#[path = "../../crates/asterism-license-server/src/protocol.rs"]
mod wire;
use ring::{
    rand::SystemRandom,
    signature::{Ed25519KeyPair, KeyPair},
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use wire::{Grant, Operation, SignedGrant};
use zeroize::{Zeroize, Zeroizing};

const DAY: i64 = 86400;
const MAX_BYTES: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Status {
    NotRegistered,
    Valid,
    Expired,
    Denied,
    ClockInvalid,
    Unavailable,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    version: u32,
    key: Vec<u8>,
    signed: Option<SignedGrant>,
    max_seen: i64,
    #[serde(default)]
    server_ahead: i64,
}
impl Drop for Record {
    fn drop(&mut self) {
        self.key.zeroize();
    }
}

#[derive(Clone)]
pub(crate) struct Trust {
    endpoint: url::Url,
    public_key: [u8; 32],
    #[cfg(test)]
    test_root: Option<reqwest::Certificate>,
}
impl Trust {
    pub(crate) fn new(endpoint: &str, public_key: [u8; 32]) -> Result<Self, &'static str> {
        let url = url::Url::parse(endpoint).map_err(|_| "invalid_endpoint")?;
        let secure = url.scheme() == "https";
        #[cfg(test)]
        let secure = secure || (url.scheme() == "http" && url.host_str() == Some("127.0.0.1"));
        if !secure
            || url.host_str().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || url.path() != "/"
        {
            return Err("invalid_endpoint");
        }
        Ok(Self {
            endpoint: url,
            public_key,
            #[cfg(test)]
            test_root: None,
        })
    }
    fn http_client(&self) -> Result<reqwest::blocking::Client, &'static str> {
        let builder = reqwest::blocking::Client::builder()
            .connect_timeout(Duration::from_secs(4))
            .timeout(Duration::from_secs(10))
            .redirect(reqwest::redirect::Policy::none());
        #[cfg(test)]
        let builder = {
            let builder = if matches!(self.endpoint.host_str(), Some("127.0.0.1" | "localhost")) {
                builder.no_proxy()
            } else {
                builder
            };
            match &self.test_root {
                Some(root) => builder.add_root_certificate(root.clone()),
                None => builder,
            }
        };
        builder.build().map_err(|_| "network_unavailable")
    }
}

fn wall_now() -> i64 {
    chrono::Utc::now().timestamp()
}
fn validate_grant(
    trust: &Trust,
    signed: &SignedGrant,
    digest: &str,
) -> Result<Grant, &'static str> {
    let g = wire::verify_signed_grant(&trust.public_key, signed)?;
    if g.device_key_digest != digest
        || g.customer_id.is_empty()
        || g.device_id.is_empty()
        || wire::decode_exact(&g.request_nonce, 32).is_err()
        || g.issued_at <= 0
        || g.valid_until < g.issued_at
        || g.valid_until - g.issued_at > wire::GRACE_SECONDS
    {
        return Err("invalid_grant_identity_or_period");
    }
    if g.denial.is_some() {
        if !g.entitlements.is_empty() || g.valid_until != g.issued_at {
            return Err("invalid_denial");
        }
    } else {
        let mut modules = std::collections::HashSet::new();
        if g.valid_until <= g.issued_at
            || !g
                .entitlements
                .iter()
                .any(|m| m.module == wire::BASE && m.valid_until == g.valid_until)
            || g.entitlements.iter().any(|m| {
                m.module.is_empty()
                    || !modules.insert(m.module.as_str())
                    || m.valid_until <= g.issued_at
                    || m.valid_until > g.valid_until
            })
        {
            return Err("invalid_entitlements");
        }
    }
    Ok(g)
}

#[cfg(windows)]
fn dpapi(bytes: &[u8], protect: bool) -> Result<Zeroizing<Vec<u8>>, &'static str> {
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::Cryptography::{
            CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
        },
    };
    if bytes.len() > MAX_BYTES {
        return Err("credential_too_large");
    }
    let input = CRYPT_INTEGER_BLOB {
        cbData: bytes.len() as u32,
        pbData: bytes.as_ptr() as *mut u8,
    };
    let context = b"asterism-license-client-state-v1";
    let entropy = CRYPT_INTEGER_BLOB {
        cbData: context.len() as u32,
        pbData: context.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    unsafe {
        let ok = if protect {
            CryptProtectData(
                &input,
                std::ptr::null(),
                &entropy,
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                std::ptr::null_mut(),
                &entropy,
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        if ok == 0 || output.pbData.is_null() {
            return Err("credential_protection_failed");
        }
        let buffer = std::slice::from_raw_parts_mut(output.pbData, output.cbData as usize);
        let result = if buffer.len() <= MAX_BYTES {
            Ok(Zeroizing::new(buffer.to_vec()))
        } else {
            Err("credential_too_large")
        };
        buffer.zeroize();
        LocalFree(output.pbData.cast());
        result
    }
}
#[cfg(not(windows))]
fn dpapi(_bytes: &[u8], _protect: bool) -> Result<Zeroizing<Vec<u8>>, &'static str> {
    Err("unsupported_device_storage")
}

fn read_record(path: &Path) -> Result<Record, &'static str> {
    crate::private_storage::protect_file(path).map_err(|_| "credential_permission")?;
    let file = fs::File::open(path).map_err(|_| "credential_read")?;
    let mut bytes = Zeroizing::new(Vec::new());
    file.take((MAX_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| "credential_read")?;
    let clear = dpapi(&bytes, false)?;
    let record: Record = serde_json::from_slice(&clear).map_err(|_| "credential_format")?;
    if record.version != 1 || record.max_seen <= 0 || !(0..=300).contains(&record.server_ahead) {
        return Err("credential_format");
    }
    Ed25519KeyPair::from_pkcs8(&record.key).map_err(|_| "credential_key_invalid")?;
    Ok(record)
}

#[cfg(windows)]
fn replace_file(from: &Path, to: &Path) -> Result<(), &'static str> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
    };
    let wide = |p: &Path| {
        p.as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect::<Vec<_>>()
    };
    if to.exists() {
        crate::private_storage::protect_file(to).map_err(|_| "credential_permission")?;
    }
    if unsafe {
        MoveFileExW(
            wide(from).as_ptr(),
            wide(to).as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    } == 0
    {
        return Err("credential_commit");
    }
    Ok(())
}
#[cfg(not(windows))]
fn replace_file(_: &Path, _: &Path) -> Result<(), &'static str> {
    Err("unsupported_device_storage")
}

fn write_record(path: &Path, record: &Record) -> Result<(), &'static str> {
    let clear = Zeroizing::new(serde_json::to_vec(record).map_err(|_| "credential_format")?);
    let blob = dpapi(&clear, true)?;
    let temp = path.with_file_name(format!("state-{}.tmp", uuid::Uuid::new_v4()));
    let result = (|| {
        let mut file = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temp)
            .map_err(|_| "credential_write")?;
        crate::private_storage::protect_file(&temp).map_err(|_| "credential_permission")?;
        file.write_all(&blob)
            .and_then(|_| file.sync_all())
            .map_err(|_| "credential_write")?;
        drop(file);
        replace_file(&temp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

pub(crate) struct Client {
    trust: Trust,
    path: PathBuf,
    record: Record,
    key: Ed25519KeyPair,
    grant: Option<Grant>,
    // Hold exclusive handle across process lifetime; a crash releases OS lock.
    _lock: fs::File,
    started: Instant,
    anchor: i64,
    clock_invalid: bool,
    storage_failed: bool,
    last_attempt: Option<Instant>,
}
impl Client {
    pub(crate) fn open(dir: &Path, trust: Trust) -> Result<Self, &'static str> {
        let dir =
            crate::private_storage::private_directory(dir).map_err(|_| "credential_directory")?;
        let mut options = fs::OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            options.share_mode(0);
        }
        let lock_path = dir.join("device.lock");
        if lock_path.exists() {
            crate::private_storage::protect_file(&lock_path)
                .map_err(|_| "credential_permission")?;
        }
        let lock = options
            .open(&lock_path)
            .map_err(|_| "device_already_open")?;
        let path = dir.join("device-state.dat");
        let now = wall_now();
        if now <= 0 {
            return Err("invalid_clock");
        }
        let mut record = match fs::symlink_metadata(&path) {
            Ok(_) => read_record(&path)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if path.with_file_name("denial-pending.dat").exists() {
                    return Err("credential_read");
                }
                let pkcs8 = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new())
                    .map_err(|_| "random_unavailable")?;
                let record = Record {
                    version: 1,
                    key: pkcs8.as_ref().to_vec(),
                    signed: None,
                    max_seen: now,
                    server_ahead: 0,
                };
                write_record(&path, &record)?;
                record
            }
            Err(_) => return Err("credential_read"),
        };
        // A denial journal is written before replacing the main cache. If a
        // crash intervened or the main replacement failed, deny rather than
        // reopening the older valid grant.
        let pending = path.with_file_name("denial-pending.dat");
        match fs::symlink_metadata(&pending) {
            Ok(_) => {
                let journal = read_record(&pending)?;
                let key = Ed25519KeyPair::from_pkcs8(&record.key)
                    .map_err(|_| "credential_key_invalid")?;
                let digest = wire::hash(key.public_key().as_ref());
                let denied = validate_grant(
                    &trust,
                    journal.signed.as_ref().ok_or("invalid_denial_journal")?,
                    &digest,
                )?;
                if journal.key != record.key || denied.denial.is_none() {
                    return Err("invalid_denial_journal");
                }
                let old = record
                    .signed
                    .as_ref()
                    .map(|sig| validate_grant(&trust, sig, &digest))
                    .transpose()?;
                if old.as_ref().is_some_and(|g| {
                    g.customer_id != denied.customer_id || g.device_id != denied.device_id
                }) {
                    return Err("invalid_denial_journal");
                }
                if old.as_ref().is_none_or(|g| denied.issued_at >= g.issued_at) {
                    let previous_max = record.max_seen;
                    record = journal;
                    record.max_seen = record.max_seen.max(previous_max);
                    write_record(&path, &record)?;
                }
                fs::remove_file(&pending).map_err(|_| "credential_commit")?;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err("credential_read"),
        }
        let key = Ed25519KeyPair::from_pkcs8(&record.key).map_err(|_| "credential_key_invalid")?;
        let digest = wire::hash(key.public_key().as_ref());
        let grant = record
            .signed
            .as_ref()
            .map(|s| validate_grant(&trust, s, &digest))
            .transpose()?;
        let clock_invalid = now < record.max_seen.saturating_sub(5);
        if now > record.max_seen {
            record.max_seen = now;
            write_record(&path, &record)?;
        }
        Ok(Self {
            trust,
            path,
            record,
            key,
            grant,
            _lock: lock,
            started: Instant::now(),
            anchor: now,
            clock_invalid,
            storage_failed: false,
            last_attempt: None,
        })
    }

    fn observe(&mut self, now: i64) -> i64 {
        let expected = self
            .anchor
            .saturating_add(self.started.elapsed().as_secs() as i64);
        if now < self.record.max_seen.saturating_sub(5) || now < expected.saturating_sub(5) {
            self.clock_invalid = true;
        }
        let effective = now.max(expected).max(self.record.max_seen);
        if effective >= self.record.max_seen.saturating_add(60) {
            self.record.max_seen = effective;
            if write_record(&self.path, &self.record).is_err() {
                self.storage_failed = true;
            }
        }
        effective
    }
    #[cfg(all(test, windows))]
    fn status(&mut self) -> Status {
        self.status_at(wall_now())
    }
    fn status_at(&mut self, wall: i64) -> Status {
        let now = self.observe(wall).saturating_add(self.record.server_ahead);
        if self.storage_failed {
            return Status::Unavailable;
        }
        if self.clock_invalid {
            return Status::ClockInvalid;
        }
        match &self.grant {
            None => Status::NotRegistered,
            Some(g) if g.denial.is_some() => Status::Denied,
            Some(g) if now >= g.valid_until => Status::Expired,
            Some(_) => Status::Valid,
        }
    }
    fn report_access(&mut self) -> Status {
        let wall = wall_now();
        let status = self.status_at(wall);
        let deadline = if status == Status::Valid {
            let effective = wall.max(self.anchor.saturating_add(self.started.elapsed().as_secs() as i64))
                .max(self.record.max_seen).saturating_add(self.record.server_ahead);
            self.grant.as_ref().and_then(|g| {
                let seconds = g.valid_until.saturating_sub(effective);
                (seconds > 0).then(|| Instant::now().checked_add(Duration::from_secs(seconds as u64))).flatten()
            })
        } else { None };
        crate::license_access::report(deadline);
        status
    }
    pub(crate) fn should_renew(&mut self) -> bool {
        let now = self
            .observe(wall_now())
            .saturating_add(self.record.server_ahead);
        self.grant
            .as_ref()
            .is_some_and(|g| self.clock_invalid || now >= g.issued_at.saturating_add(DAY))
            && self
                .last_attempt
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(900))
    }
    pub(crate) fn register(&mut self, token: &str) -> Result<(), &'static str> {
        if self.grant.is_some() {
            return Err("already_registered");
        }
        self.exchange(Operation::Register, Some(token))
    }
    pub(crate) fn renew(&mut self) -> Result<(), &'static str> {
        if self.grant.is_none() {
            return Err("not_registered");
        }
        self.exchange(Operation::Renew, None)
    }
    fn exchange(&mut self, operation: Operation, token: Option<&str>) -> Result<(), &'static str> {
        self.last_attempt = Some(Instant::now());
        let digest = token
            .map(wire::token_digest)
            .transpose()?
            .unwrap_or_default();
        let public_key = wire::encode(self.key.public_key().as_ref());
        let http = self.trust.http_client()?;
        let challenge: wire::ChallengeResponse = post(
            &http,
            &self.trust,
            "v1/challenge",
            &wire::ChallengeRequest {
                operation,
                public_key: public_key.clone(),
            },
        )?;
        wire::decode_exact(&challenge.nonce, 32)?;
        let proof = wire::proof_message(operation, &public_key, &challenge.nonce, &digest);
        let mut request = wire::ProofRequest {
            operation,
            public_key,
            nonce: challenge.nonce.clone(),
            signature: wire::encode(self.key.sign(&proof).as_ref()),
            registration_key: token.map(str::to_owned),
        };
        let response: Result<SignedGrant, _> = post(&http, &self.trust, "v1/prove", &request);
        if let Some(token) = request.registration_key.as_mut() {
            token.zeroize();
        }
        self.accept(response?, &challenge.nonce, wall_now())
    }
    fn accept(&mut self, signed: SignedGrant, nonce: &str, now: i64) -> Result<(), &'static str> {
        let digest = wire::hash(self.key.public_key().as_ref());
        let grant = validate_grant(&self.trust, &signed, &digest)?;
        if grant.request_nonce != nonce
            || grant.issued_at > now.saturating_add(300)
            || grant.issued_at < now.saturating_sub(300)
            || self.grant.as_ref().is_some_and(|old| {
                grant.issued_at < old.issued_at
                    || grant.customer_id != old.customer_id
                    || grant.device_id != old.device_id
            })
        {
            return Err("stale_or_wrong_grant");
        }
        // Signed denial is committed just like a positive response. Never extend
        // expiry using local time, retry count, or the previous cached grant.
        self.record.signed = Some(signed);
        self.record.max_seen = now;
        // Never let a locally slow clock extend a grant beyond the server's
        // deadline; retain only the nonnegative offset proven by its signature.
        self.record.server_ahead = grant.issued_at.saturating_sub(now).max(0);
        let denied = grant.denial.is_some();
        self.grant = Some(grant);
        self.anchor = now;
        self.started = Instant::now();
        self.clock_invalid = false;
        let pending = self.path.with_file_name("denial-pending.dat");
        if denied {
            // Best effort independent durable write, then main commit.
            let _ = write_record(&pending, &self.record);
        }
        self.storage_failed = write_record(&self.path, &self.record).is_err();
        if !self.storage_failed && pending.exists() {
            self.storage_failed = fs::remove_file(&pending).is_err();
        }
        if self.storage_failed {
            return Err("credential_commit");
        }
        Ok(())
    }
}
impl Drop for Client {
    fn drop(&mut self) {
        if !self.storage_failed {
            self.observe(wall_now());
            // Preserve the last observed second across ordinary shutdowns,
            // not only each minute's crash-recovery checkpoint.
            self.record.max_seen = self.record.max_seen.max(wall_now());
            let _ = write_record(&self.path, &self.record);
        }
    }
}
fn post<T: serde::Serialize, U: serde::de::DeserializeOwned>(
    http: &reqwest::blocking::Client,
    trust: &Trust,
    path: &str,
    request: &T,
) -> Result<U, &'static str> {
    let url = trust.endpoint.join(path).map_err(|_| "invalid_endpoint")?;
    // Limit response and do not include reqwest errors/URLs or registration tokens in logs.
    let response = http
        .post(url)
        .json(request)
        .send()
        .map_err(|_| "network_unavailable")?;
    if !response.status().is_success() {
        return Err("server_rejected");
    }
    let mut bytes = Vec::new();
    response
        .take((MAX_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| "network_unavailable")?;
    if bytes.len() > MAX_BYTES {
        return Err("response_too_large");
    }
    serde_json::from_slice(&bytes).map_err(|_| "invalid_response")
}


use wire::{AdminDeviceState, AdminDeviceSummary, AdminReplaceRequest, AdminReplacement};

fn admin_post<U: serde::de::DeserializeOwned>(
    http: &reqwest::blocking::Client, trust: &Trust, credential: &str,
    path: &str, request: Option<&AdminReplaceRequest>,
) -> Result<U, &'static str> {
    let _decoded = Zeroizing::new(wire::decode_exact(credential, 32)?);
    let url = trust.endpoint.join(path).map_err(|_| "invalid_endpoint")?;
    let bearer = Zeroizing::new(format!("Bearer {credential}"));
    let mut authorization = reqwest::header::HeaderValue::from_str(&bearer)
        .map_err(|_| "invalid_credential")?;
    authorization.set_sensitive(true);
    let builder = http.post(url).header(reqwest::header::AUTHORIZATION, authorization);
    let builder = if let Some(request) = request { builder.json(request) } else { builder };
    let response = builder.send().map_err(|_| "network_unavailable")?;
    if !response.status().is_success() { return Err("server_rejected"); }
    let mut bytes = Vec::new();
    response.take((MAX_BYTES + 1) as u64).read_to_end(&mut bytes)
        .map_err(|_| "network_unavailable")?;
    if bytes.len() > MAX_BYTES { return Err("response_too_large"); }
    serde_json::from_slice(&bytes).map_err(|_| "invalid_response")
}

enum AdminCommand {
    List,
    Replace(AdminReplaceRequest),
}
enum AdminResult {
    Devices(Vec<AdminDeviceSummary>),
    Receipt(Vec<AdminDeviceSummary>, Option<i64>),
}
fn admin_exchange(trust: &Trust, credential: &str, command: AdminCommand) -> Result<AdminResult, &'static str> {
    let http = trust.http_client()?;
    let list = || admin_post::<Vec<AdminDeviceSummary>>(&http, trust, credential, "v1/customer-admin/devices", None);
    match command {
        AdminCommand::List => Ok(AdminResult::Devices(list()?)),
        AdminCommand::Replace(request) => {
            let receipt: AdminReplacement = admin_post(&http, trust, credential, "v1/customer-admin/replace", Some(&request))?;
            // An idempotent reply can refer to a key already redeemed by another PC.
            // Only expose the retained key after authoritative scoped inventory agrees.
            let devices = list()?;
            let device = devices.iter().find(|row| row.device_id == request.device_id)
                .ok_or("invalid_response")?;
            let expires = match device.state {
                AdminDeviceState::ReplacementPending if device.pending_until == Some(receipt.expires_at) => Some(receipt.expires_at),
                AdminDeviceState::ReplacementConsumed | AdminDeviceState::ReplacementRecoverable => None,
                _ => return Err("invalid_response"),
            };
            Ok(AdminResult::Receipt(devices, expires))
        }
    }
}

struct PendingReplacement {
    device: String,
    token: Zeroizing<String>,
    expires: Option<i64>,
}
impl PendingReplacement {
    fn new(device: String) -> Result<Self, &'static str> {
        Ok(Self { device, token: Zeroizing::new(wire::random_token()?), expires: None })
    }
    fn request(&self) -> Result<AdminReplaceRequest, &'static str> {
        Ok(AdminReplaceRequest { device_id: self.device.clone(), registration_digest: wire::token_digest(&self.token)? })
    }
}

#[derive(Default)]
struct AdminPanel {
    opened: bool,
    credential: Zeroizing<String>,
    devices: Option<Vec<AdminDeviceSummary>>,
    selected: String,
    confirm: bool,
    pending: Option<PendingReplacement>,
    job: Option<std::sync::mpsc::Receiver<Result<AdminResult, &'static str>>>,
    message: &'static str,
}
impl AdminPanel {
    fn start(&mut self, trust: &Trust, command: AdminCommand) {
        if self.job.is_some() { return; }
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let credential = Zeroizing::new(self.credential.trim().to_owned());
        let trust = trust.clone();
        self.job = Some(rx);
        self.message = "서버 확인 중";
        std::thread::spawn(move || {
            let _ = tx.send(admin_exchange(&trust, &credential, command));
        });
    }
    fn selected_device(&self) -> Option<&AdminDeviceSummary> {
        self.devices.as_ref()?.iter().find(|row| row.device_id == self.selected)
    }
    fn selectable(&self) -> bool {
        self.selected_device().is_some_and(|row| matches!(row.state, AdminDeviceState::Active | AdminDeviceState::ReplacementRecoverable))
    }
    fn request_replacement(&mut self, trust: &Trust) {
        if self.job.is_some() { return; }
        if self.pending.is_none() {
            if !self.confirm || !self.selectable() { return; }
            match PendingReplacement::new(self.selected.clone()) {
                Ok(pending) => self.pending = Some(pending),
                Err(_) => { self.message = "등록키를 생성하지 못했습니다."; return; }
            }
        }
        self.confirm = false;
        if let Some(pending) = self.pending.as_mut() {
            if let Ok(request) = pending.request() {
                pending.expires = None;
                self.start(trust, AdminCommand::Replace(request));
            }
        }
    }
    fn poll(&mut self) {
        use std::sync::mpsc::TryRecvError;
        let Some(job) = self.job.as_ref() else { return; };
        let result = match job.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err("network_unavailable"),
        };
        self.job = None;
        match result {
            Ok(AdminResult::Devices(devices)) => {
                self.devices = Some(devices);
                self.selected.clear();
                self.message = "목록을 확인했습니다.";
            }
            Ok(AdminResult::Receipt(devices, expires)) => {
                self.devices = Some(devices);
                if let Some(expires) = expires {
                    if let Some(pending) = self.pending.as_mut() { pending.expires = Some(expires); }
                    self.message = "새 PC 등록키를 준비했습니다.";
                } else {
                    self.pending = None;
                    self.message = "등록키가 사용되었거나 만료되었습니다. 목록을 확인하세요.";
                }
            }
            Err(_) => {
                self.message = if self.pending.is_some() {
                    "교체 결과를 확인하지 못했습니다. 같은 요청으로 다시 확인하세요."
                } else {
                    self.devices = None;
                    self.selected.clear();
                    "관리자 키 또는 서버 연결을 확인하세요."
                };
            }
        }
    }
    fn label(row: &AdminDeviceSummary) -> String {
        let when = chrono::DateTime::<chrono::Utc>::from_timestamp(row.created_at, 0)
            .map(|t| t.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string())
            .unwrap_or_else(|| "등록일 미확인".into());
        let state = match row.state {
            AdminDeviceState::Active => "사용 중",
            AdminDeviceState::Revoked => "사용 해제",
            AdminDeviceState::ReplacementPending => "교체 대기",
            AdminDeviceState::ReplacementRecoverable => "등록키 재발급 가능",
            AdminDeviceState::ReplacementConsumed => "교체 완료",
        };
        format!("{when} ({state})")
    }
    fn show_admin(&mut self, ctx: &eframe::egui::Context, area: eframe::egui::Rect, trust: &Trust, current_device: Option<&str>) {
        self.poll();
        let busy = self.job.is_some();
        if busy { ctx.request_repaint_after(Duration::from_millis(100)); }
        let mut close = false;
        let mut load = false;
        let mut replace = false;
        let mut back = false;
        let title = "고객사 PC 관리";
        crate::popup::modal_backdrop(ctx,"license-customer-admin-dim",false);
        crate::popup::bounded_modal_window(ctx,title,"license-customer-admin",area,crate::theme::MODAL_DEFAULT_MAX_WIDTH)
            .show(ctx,|ui|{
            crate::popup::modal_flow_workspace(ui, |workspace| {
                close = workspace.header(title, "닫기", !busy);
                workspace.fixed_form_region("license-admin-body",crate::popup::modal_editor_body_max_height(area.height()).min(340.0),|ui| {
                    crate::popup::modal_labeled_row(ui, "관리자 키", |row| {
                        let width = row.available_width().max(1.0);
                        let edit = crate::input::singleline_editor(&mut *self.credential,
                            crate::typography::input_control_font(), width,
                            eframe::egui::Align::LEFT, crate::typography::form_input_text_margin())
                            .password(true).char_limit(43);
                        crate::input::allocate_singleline_field(row,
                            eframe::egui::vec2(width, crate::theme::INPUT_HEIGHT),
                            edit, Some(!busy && self.devices.is_none() && self.pending.is_none()));
                    });
                    if let Some(id) = current_device {
                        crate::popup::modal_labeled_row(ui, "이 PC ID", |row| {
                            row.label(crate::typography::body(id));
                        });
                    }
                    if let Some(devices) = &self.devices {
                        let caption = devices.iter().find(|row| row.device_id == self.selected)
                            .map(Self::label).unwrap_or_else(|| "PC 선택".into());
                        crate::popup::modal_labeled_row(ui, "등록된 PC", |row| {
                            let width = row.available_width();
                            crate::dropdown::management_dropdown(row, &caption, width,
                                !busy && !self.confirm && self.pending.is_none() && !devices.is_empty(), |menu| {
                                    for row in devices {
                                        let label = format!("{} / {}", Self::label(row), row.device_id);
                                        crate::dropdown::management_dropdown_option(menu, &mut self.selected, row.device_id.clone(), &label);
                                    }
                                });
                        });
                        if let Some(row) = self.selected_device() {
                            crate::popup::modal_labeled_row(ui, "선택 PC ID", |ui| { ui.label(crate::typography::body(&row.device_id)); });
                            if let Some(until) = row.pending_until.and_then(|s| chrono::DateTime::<chrono::Utc>::from_timestamp(s, 0)) {
                                ui.label(crate::typography::body(&format!("교체 대기 종료: {}", until.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M:%S"))));
                            }
                        }
                    }
                    if self.confirm {
                        crate::popup::modal_labeled_row(ui,"온라인 인증",|row| { row.label(crate::typography::body("선택 PC 해제")); });
                        crate::popup::modal_labeled_row(ui,"오프라인 이용권",|row| { row.label(crate::typography::body("기존 만료일까지 유지")); });
                    }
                    if let Some(pending) = &self.pending {
                        crate::popup::modal_labeled_row(ui,"창 닫기",|row| { row.label(crate::typography::body("등록키 표시 종료")); });
                        crate::popup::modal_labeled_row(ui,"미사용 키 재발급",|row| { row.label(crate::typography::body("만료 후 가능")); });
                        if let Some(expires) = pending.expires {
                            if expires > wall_now() {
                                crate::popup::modal_labeled_row(ui,"새 PC 등록키",|row| { row.label(crate::typography::body(pending.token.as_str())); });
                                if let Some(t) = chrono::DateTime::<chrono::Utc>::from_timestamp(expires, 0) {
                                    ui.label(crate::typography::body(&format!("만료: {}", t.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M:%S"))));
                                }
                                ctx.request_repaint_after(Duration::from_secs(1));
                            } else {
                                crate::popup::modal_labeled_row(ui,"등록키",|row| { row.label(crate::typography::body("만료 (PC 목록 재확인)")); });
                            }
                        }
                    }
                    ui.label(crate::typography::body(self.message));
                });
                workspace.footer_single(|ui| {
                    if self.confirm {
                        back = crate::button::action(ui, "취소", crate::theme::ButtonRole::Standard, !busy).clicked();
                        replace = crate::button::action(ui, "교체 확정", crate::theme::ButtonRole::Primary, !busy && self.selectable()).clicked();
                    } else if let Some(pending) = &self.pending {
                        if pending.expires.is_none() {
                            replace = crate::button::action(ui, "같은 요청 다시 확인", crate::theme::ButtonRole::Primary, !busy).clicked();
                        } else {
                            if pending.expires.is_some_and(|t|t>wall_now()) {
                                replace = crate::button::action(ui,"등록 상태 확인",crate::theme::ButtonRole::Standard,!busy).clicked();
                            }
                            close |= crate::button::action(ui, "완료", crate::theme::ButtonRole::Primary, !busy).clicked();
                        }
                    } else {
                        load = crate::button::action(ui, "PC 목록 확인", crate::theme::ButtonRole::Standard,
                            !busy && wire::decode_exact(self.credential.trim(), 32).is_ok()).clicked();
                        if crate::button::action(ui, "PC 교체", crate::theme::ButtonRole::Primary,
                            !busy && self.selectable()).clicked() { self.confirm = true; }
                    }
                });
            });
        });
        if close && !busy { *self = Self::default(); return; }
        if back { self.confirm = false; }
        if load { self.start(trust, AdminCommand::List); }
        if replace { self.request_replacement(trust); }
    }
}

// A dedicated worker owns the private key and blocking HTTP client. The UI
// polls only a bounded status channel; no networking or DPAPI on the UI thread.
enum Command {
    Register(Zeroizing<String>),
    Refresh,
}
struct Worker {
    tx: std::sync::mpsc::SyncSender<Command>,
    rx: std::sync::mpsc::Receiver<(Status, bool, Option<String>)>,
}
impl Worker {
    fn start(dir: PathBuf, trust: Trust) -> Self {
        use std::sync::mpsc;
        let (tx, commands) = mpsc::sync_channel(1);
        let (updates, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let Ok(mut client) = Client::open(&dir, trust) else {
                crate::license_access::report(None);
                let _ = updates.send((Status::Unavailable, true, None));
                return;
            };
            let initial = (client.report_access(), false, client.grant.as_ref().map(|g| g.device_id.clone()));
            if updates.send(initial.clone()).is_err() { return; }
            let mut previous = Some(initial);
            loop {
                let mut failed = previous.as_ref().is_some_and(|(_, failed, _)| *failed);
                let mut completed = false;
                match commands.recv_timeout(Duration::from_secs(1)) {
                    Ok(Command::Register(token)) => {
                        completed = true;
                        failed = client.register(&token).is_err();
                    }
                    Ok(Command::Refresh) => {
                        completed = true;
                        failed = client.renew().is_err();
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        if client.should_renew() {
                            failed = client.renew().is_err()
                        }
                    }
                }
                let report = (client.report_access(), failed, client.grant.as_ref().map(|g| g.device_id.clone()));
                if completed || previous.as_ref() != Some(&report) {
                    if updates.send(report.clone()).is_err() {
                        break;
                    }
                    previous = Some(report);
                }
            }
        });
        Self { tx, rx }
    }
}

pub(crate) struct Panel {
    initialized: bool,
    worker: Option<Worker>,
    status: Option<Status>,
    token: Zeroizing<String>,
    busy: bool,
    failed: bool,
    dismissed: bool,
    trust: Option<Trust>,
    current_device: Option<String>,
    admin: AdminPanel,
}
impl Default for Panel {
    fn default() -> Self {
        Self {
            initialized: false,
            worker: None,
            status: None,
            token: Zeroizing::new(String::new()),
            busy: false,
            failed: false,
            dismissed: false,
            trust: None,
            current_device: None,
            admin: AdminPanel::default(),
        }
    }
}
impl Panel {
    /// Explicit release configuration only. With no build-time trust anchor,
    /// LIC-03 does not touch disk, network, existing workspace, or app behavior.
    fn initialize(&mut self) {
        self.initialized = true;
        match (
            option_env!("ASTERISM_LICENSE_ENDPOINT"),
            option_env!("ASTERISM_LICENSE_PUBLIC_KEY"),
        ) {
            (None, None) => return,
            (Some(endpoint), Some(key)) => {
                let trust = Self::trust_from_config(endpoint,key);
                let dir = std::env::var_os("LOCALAPPDATA")
                    .map(PathBuf::from)
                    .filter(|p| p.is_absolute())
                    .map(|p| p.join("AsterismLicense"));
                self.trust = trust.clone();
                if let (Some(trust), Some(dir)) = (trust, dir) {
                    self.worker = Some(Worker::start(dir, trust));
                    return;
                }
            }
            _ => {}
        }
        self.status = Some(Status::Unavailable);
    }
    pub(crate) fn at_startup() -> Self {
        let mut panel = Self::default();
        panel.initialize();
        // Only protected local credential loading; no HTTP wait.
        if let Some(worker) = panel.worker.as_ref() {
            if let Ok((status, failed, device)) = worker.rx.recv_timeout(Duration::from_secs(2)) {
                panel.current_device = device;
                panel.status = Some(status);
                panel.failed = failed;
            }
        }
        panel
    }
    fn trust_from_config(endpoint:&str,key:&str) -> Option<Trust> {
        wire::decode_exact(key,32).ok()
            .and_then(|v| <[u8;32]>::try_from(v).ok())
            .and_then(|key| Trust::new(endpoint,key).ok())
    }
    pub(crate) fn configured() -> bool {
        match (option_env!("ASTERISM_LICENSE_ENDPOINT"),option_env!("ASTERISM_LICENSE_PUBLIC_KEY")) {
            (Some(endpoint),Some(key)) => Self::trust_from_config(endpoint,key).is_some(),
            _ => false,
        }
    }
    pub(crate) fn request_admin(ctx: &eframe::egui::Context) {
        ctx.data_mut(|data| data.insert_temp(eframe::egui::Id::new("license-admin-request"), true));
    }
    pub(crate) fn show(&mut self, ctx: &eframe::egui::Context, area: eframe::egui::Rect) {
        if !self.initialized {
            self.initialize();
        }
        if let Some(worker) = self.worker.as_ref() {
            while let Ok((status, failed, device)) = worker.rx.try_recv() {
                self.current_device = device;
                if self.status != Some(status) {
                    self.dismissed = false;
                }
                self.status = Some(status);
                self.failed = failed;
                self.busy = false;
            }
            ctx.request_repaint_after(Duration::from_millis(if self.busy { 200 } else { 1000 }));
        }
        let requested = ctx.data_mut(|data| data.remove_temp::<bool>(eframe::egui::Id::new("license-admin-request"))).unwrap_or(false);
        if requested && self.trust.is_some() && !self.busy { self.admin.opened = true; }
        if self.admin.opened {
            if let Some(trust) = self.trust.as_ref() {
                self.admin.show_admin(ctx, area, trust, self.current_device.as_deref());
            }
            return;
        }
        if self.dismissed || self.status.is_none(){return;}
        let status=self.status.unwrap();
        let restart=status==Status::Valid&&crate::license_access::maintenance_restart_required();
        if status==Status::Valid&&!restart{return;}
        let mut submit = false;
        let mut close = false;
        let mut admin = false;
        let title = if restart{"라이선스 인증 완료"}else{"라이선스 등록"};
        crate::popup::show_decision_window(ctx, title, "license-registration", area, |ui| {
            crate::popup::decision_workspace(ui, |decision| {
                close = decision.header(title, if restart{"닫기"}else{"나중에"}, !self.busy);
                decision.body(|ui| {
                    if restart{
                        ui.add(eframe::egui::Label::new(crate::typography::body(crate::license_access::RESTART_REQUIRED)).wrap());
                        return;
                    }
                    let status_label = match status {
                        Status::NotRegistered => "미등록",
                        Status::Expired => "이용기간 만료",
                        Status::Denied => "이용 중지",
                        Status::ClockInvalid => "PC 날짜/시간 확인",
                        Status::Unavailable => "인증 정보 확인 실패",
                        Status::Valid => "인증 완료",
                    };
                    let progress = if self.busy {
                        "인증 중"
                    } else if self.failed {
                        if status == Status::NotRegistered {
                            "등록키/연결 확인"
                        } else {
                            "연결 상태 확인"
                        }
                    } else {
                        "대기"
                    };
                    crate::popup::modal_labeled_row(ui, "인증 상태", |row| {
                        row.add(crate::ui_primitives::truncated_label(
                            crate::typography::body(status_label),
                        ));
                    });
                    if status == Status::NotRegistered {
                        crate::popup::modal_labeled_row(ui, "등록키", |row| {
                            let width = row.available_width().max(1.0);
                            let edit = crate::input::singleline_editor(
                                &mut *self.token,
                                crate::typography::input_control_font(),
                                width,
                                eframe::egui::Align::LEFT,
                                crate::typography::form_input_text_margin(),
                            )
                            .password(true)
                            .char_limit(43);
                            crate::input::allocate_singleline_field(
                                row,
                                eframe::egui::vec2(width, crate::theme::INPUT_HEIGHT),
                                edit,
                                Some(!self.busy),
                            );
                        });
                    }
                    crate::popup::modal_labeled_row(ui, "진행 상태", |row| {
                        row.add(crate::ui_primitives::truncated_label(
                            crate::typography::body(progress),
                        ));
                    });
                });
                decision.actions(|ui| {
                    if restart{
                        if crate::button::action(ui,"확인",crate::theme::ButtonRole::Primary,true).clicked(){close=true;}
                        return;
                    }
                    let label = if status == Status::NotRegistered {
                        "등록"
                    } else {
                        "다시 인증"
                    };
                    let enabled = self.worker.is_some()
                        && !self.busy
                        && (status != Status::NotRegistered
                            || wire::decode_exact(self.token.trim(), 32).is_ok())
                        && status != Status::Unavailable;
                    if self.trust.is_some() {
                        admin = crate::button::action(ui, "고객사 PC 관리", crate::theme::ButtonRole::Standard, !self.busy).clicked();
                    }
                    submit = crate::button::action(
                        ui,
                        label,
                        crate::theme::ButtonRole::Primary,
                        enabled,
                    )
                    .clicked();
                });
            });
        });
        if admin { self.token.zeroize(); self.admin.opened = true; }
        if close {
            self.dismissed = true;
            self.token.zeroize();
        }
        if submit {
            if let Some(w) = self.worker.as_ref() {
                let cmd = if status == Status::NotRegistered {
                    Command::Register(Zeroizing::new(self.token.trim().to_owned()))
                } else {
                    Command::Refresh
                };
                if w.tx.try_send(cmd).is_ok() {
                    self.busy = true;
                    self.failed = false;
                    self.token.zeroize();
                }
            }
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let p = std::env::temp_dir().join(format!(
                "asterism-license-client-test-{}",
                uuid::Uuid::new_v4()
            ));
            fs::create_dir(&p).unwrap();
            Self(p)
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    struct Server {
        endpoint: String,
        key: [u8; 32],
        token: Zeroizing<String>,
        root: PathBuf,
        executable: PathBuf,
        child: Option<std::process::Child>,
    }
    impl Server {
        fn command(executable: &Path, root: &Path, args: &[&str]) -> std::process::Command {
            use std::os::windows::process::CommandExt;
            let mut c = std::process::Command::new(executable);
            c.arg(root).args(args).creation_flags(0x08000000);
            c
        }
        fn call(executable: &Path, root: &Path, args: &[&str]) -> String {
            let out = Self::command(executable, root, args)
                .output()
                .expect("synthetic server CLI failed to launch");
            assert!(
                out.status.success(),
                "synthetic server CLI failed: {}",
                args[0]
            );
            String::from_utf8(out.stdout).unwrap().trim().to_owned()
        }
        fn start(root: &Path) -> Self {
            use std::{
                io::{BufRead, BufReader},
                process::Stdio,
            };
            let executable = PathBuf::from(
                std::env::var_os("ASTERISM_LICENSE_TEST_SERVER")
                    .expect("explicit synthetic server executable required"),
            );
            assert!(executable.is_absolute() && executable.is_file());
            let now = wall_now();
            Self::call(&executable, root, &["init"]);
            Self::call(&executable, root, &["create-customer", "qa-client", "1"]);
            Self::call(
                &executable,
                root,
                &[
                    "set-entitlement",
                    "qa-client",
                    "base",
                    "direct",
                    &(now + 3 * DAY).to_string(),
                    "true",
                ],
            );
            Self::call(
                &executable,
                root,
                &[
                    "set-entitlement",
                    "qa-client",
                    "cafe24",
                    "platform",
                    &(now + DAY).to_string(),
                    "true",
                ],
            );
            let token = Zeroizing::new(Self::call(
                &executable,
                root,
                &["issue-key", "qa-client", &(now + 3600).to_string()],
            ));
            let key = wire::decode_exact(&Self::call(&executable, root, &["public-key"]), 32)
                .unwrap()
                .try_into()
                .unwrap();
            let mut child = Self::command(&executable, root, &["serve", "0"])
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .unwrap();
            let stdout = child.stdout.take().unwrap();
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let mut line = String::new();
                let _ = BufReader::new(stdout).read_line(&mut line);
                let _ = tx.send(line);
            });
            let mut server = Self {
                endpoint: String::new(),
                key,
                token,
                root: root.to_owned(),
                executable,
                child: Some(child),
            };
            let line = rx
                .recv_timeout(Duration::from_secs(5))
                .expect("local test server didn't become ready");
            let addr = line
                .trim()
                .strip_prefix("License server listening on ")
                .expect("invalid test server address");
            let addr: std::net::SocketAddr = addr.parse().unwrap();
            assert!(addr.ip().is_loopback());
            server.endpoint = format!("http://{addr}/");
            server
        }
        fn trust(&self) -> Trust {
            Trust::new(&self.endpoint, self.key).unwrap()
        }
        fn revoke(&self, device: &str) {
            Self::call(
                &self.executable,
                &self.root,
                &["revoke-device", "qa-client", device],
            );
        }
        fn stop(&mut self) {
            if let Some(mut child) = self.child.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }
    impl Drop for Server {
        fn drop(&mut self) {
            self.stop();
        }
    }
    #[test]
    #[ignore = "requires synthetic loopback server and Python/OpenSSL TLS fixture; explicitly executed by Native CI"]
    fn license_client_https_validates_root_host_and_rejects_redirect() {
        use std::{io::{BufRead, BufReader}, process::{Command, Stdio}};
        use std::os::windows::process::CommandExt;
        struct Proxy(std::process::Child);
        impl Drop for Proxy {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        let f = Fixture::new();
        let server = Server::start(&f.0.join("server"));
        let tls_dir = f.0.join("tls");
        fs::create_dir(&tls_dir).unwrap();
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/license_https_fixture.py");
        let openssl = std::env::var_os("ASTERISM_LICENSE_TEST_OPENSSL")
            .expect("explicit test OpenSSL executable required");
        let mut proxy = Proxy(Command::new("python")
            .arg(script).arg(openssl).arg(&tls_dir)
            .arg(server.endpoint.as_str())
            .creation_flags(0x08000000).stdout(Stdio::piped()).stderr(Stdio::null())
            .spawn().unwrap());
        let stdout = proxy.0.stdout.take().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let reader = std::thread::spawn(move || {
            let mut line = String::new();
            let _ = BufReader::new(stdout).read_line(&mut line);
            let _ = tx.send(line);
        });
        let line = rx.recv_timeout(Duration::from_secs(30)).expect("TLS fixture startup timed out");
        reader.join().unwrap();
        let ports: Vec<u16> = line.split_whitespace().map(|v| v.parse().unwrap()).collect();
        assert_eq!(ports.len(), 2);
        let root = reqwest::Certificate::from_pem(&fs::read(tls_dir.join("ca.pem")).unwrap()).unwrap();
        let trust = |host: &str, port: u16, add_root: bool| {
            let mut t = Trust::new(&format!("https://{host}:{port}/"), server.key).unwrap();
            if add_root { t.test_root = Some(root.clone()); }
            t
        };
        let dir = f.0.join("client");
        let admin = Zeroizing::new(Server::call(&server.executable, &server.root,
            &["issue-customer-admin", "qa-client", &(wall_now() + 3600).to_string()]));
        for (t, expected) in [
            (trust("127.0.0.1", ports[0], false), "network_unavailable"),
            (trust("localhost", ports[0], true), "network_unavailable"),
            (trust("127.0.0.1", ports[1], true), "server_rejected"),
        ] {
            let mut client = Client::open(&dir, t.clone()).unwrap();
            assert_eq!(client.register(&server.token), Err(expected));
            assert_eq!(client.status(), Status::NotRegistered);
            assert!(matches!(admin_exchange(&t, &admin, AdminCommand::List), Err(e) if e == expected));
        }
        let t = trust("127.0.0.1", ports[0], true);
        let mut client = Client::open(&dir, t.clone()).unwrap();
        client.register(&server.token).unwrap();
        let device = client.grant.as_ref().unwrap().device_id.clone();
        assert_eq!(client.status(), Status::Valid);
        assert!(matches!(admin_exchange(&t, &admin, AdminCommand::List),
            Ok(AdminResult::Devices(rows)) if rows.len() == 1 && rows[0].device_id == device));
        drop(client);
        let mut client = Client::open(&dir, t).unwrap();
        assert_eq!(client.status(), Status::Valid);
        client.renew().unwrap();
        assert_eq!(client.grant.as_ref().unwrap().device_id, device);
        server.revoke(&device);
        client.renew().unwrap();
        assert_eq!(client.status(), Status::Denied);
        drop(client);
        let mut client = Client::open(&dir, trust("127.0.0.1", ports[0], true)).unwrap();
        assert_eq!(client.status(), Status::Denied);
    }

    #[test]
    #[ignore = "requires separately built synthetic loopback server; explicitly executed by Native CI"]
    fn license_client_real_http_dpapi_reopen_expiry_and_denial() {
        let f = Fixture::new();
        let root = f.0.join("server");
        let mut server = Server::start(&root);
        let dir = f.0.join("client");
        let mut panel = Panel {
            initialized: true,
            worker: Some(Worker::start(dir.clone(), server.trust())),
            ..Default::default()
        };
        let ctx = crate::ui_test_support::test_context();
        let area = eframe::egui::Rect::from_min_size(
            eframe::egui::Pos2::ZERO,
            eframe::egui::vec2(1920.0, 1080.0),
        );
        let paint = |panel: &mut Panel, events: Vec<eframe::egui::Event>| {
            ctx.run(
                eframe::egui::RawInput {
                    screen_rect: Some(area),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    crate::overlay::begin_frame(ctx);
                    panel.show(ctx, area);
                    crate::overlay::finish_frame(ctx);
                },
            )
        };
        let deadline = Instant::now() + Duration::from_secs(6);
        while panel.status != Some(Status::NotRegistered) && Instant::now() < deadline {
            let _ = paint(&mut panel, vec![]);
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(panel.status, Some(Status::NotRegistered));
        panel.token = Zeroizing::new(server.token.to_string());
        let _ = paint(&mut panel, vec![]);
        let output = paint(&mut panel, vec![]);
        let rects = crate::ui_test_support::painted_text_rects(&output, "\u{b4f1}\u{b85d}");
        assert_eq!(rects.len(), 1);
        assert!(crate::ui_test_support::painted_text_rects(&output, &server.token).is_empty());
        // Same registration geometry for waiting, busy and failure states;
        // a network error does not move the submit target.
        let resting = rects[0].0;
        panel.busy = true;
        let busy = paint(&mut panel, vec![]);
        let busy_rect = crate::ui_test_support::painted_text_rects(&busy, "\u{b4f1}\u{b85d}")[0].0;
        panel.busy = false;
        panel.failed = true;
        let failed = paint(&mut panel, vec![]);
        let fail_rect =
            crate::ui_test_support::painted_text_rects(&failed, "\u{b4f1}\u{b85d}")[0].0;
        assert!(
            (resting.min - busy_rect.min).length() < 1.0
                && (resting.max - busy_rect.max).length() < 1.0
        );
        assert!(
            (resting.min - fail_rect.min).length() < 1.0
                && (resting.max - fail_rect.max).length() < 1.0
        );
        panel.failed = false;
        let _ = paint(&mut panel, vec![]);

        let pos = rects[0].0.center();
        let pointer = |pressed| eframe::egui::Event::PointerButton {
            pos,
            button: eframe::egui::PointerButton::Primary,
            pressed,
            modifiers: eframe::egui::Modifiers::NONE,
        };
        let _ = paint(
            &mut panel,
            vec![eframe::egui::Event::PointerMoved(pos), pointer(true)],
        );
        let _ = paint(&mut panel, vec![pointer(false)]);
        assert!(panel.busy);
        let deadline = Instant::now() + Duration::from_secs(15);
        while panel.status != Some(Status::Valid) && Instant::now() < deadline {
            let _ = paint(&mut panel, vec![]);
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(panel.status, Some(Status::Valid));
        assert!(!panel.busy);
        assert!(panel.token.is_empty());
        assert!(Client::open(&dir, server.trust()).is_err());
        drop(panel);
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut client = loop {
            if let Ok(client) = Client::open(&dir, server.trust()) {
                break client;
            }
            assert!(
                Instant::now() < deadline,
                "worker did not release credential lock"
            );
            std::thread::sleep(Duration::from_millis(50));
        };
        assert_eq!(client.status(), Status::Valid);
        assert!(!client.should_renew());
        let signed = client.record.signed.clone().unwrap();
        let grant = client.grant.clone().unwrap();
        assert!(grant.valid_until <= grant.issued_at + 3 * DAY);
        let module = grant
            .entitlements
            .iter()
            .find(|e| e.module == "cafe24")
            .unwrap();
        assert!(
            module.valid_until <= grant.issued_at + DAY && module.valid_until < grant.valid_until
        );
        let raw = fs::read(&client.path).unwrap();
        assert!(serde_json::from_slice::<serde_json::Value>(&raw).is_err());
        let mut other = Client::open(&f.0.join("other"), server.trust()).unwrap();
        assert!(other.register(&server.token).is_err());
        assert!(other
            .accept(signed.clone(), &grant.request_nonce, wall_now())
            .is_err());
        assert_eq!(other.status(), Status::NotRegistered);
        drop(other);
        drop(client);
        let mut client = Client::open(&dir, server.trust()).unwrap();
        assert_eq!(client.status(), Status::Valid);
        assert_eq!(client.grant.as_ref().unwrap().device_id, grant.device_id);
        client.renew().unwrap();
        let original = client.trust.clone();
        let offline = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}/", offline.local_addr().unwrap());
        drop(offline);
        client.trust = Trust::new(&endpoint, server.key).unwrap();
        let cached = client.record.signed.as_ref().unwrap().payload.clone();
        assert!(client.renew().is_err());
        assert_eq!(client.status(), Status::Valid);
        assert_eq!(client.record.signed.as_ref().unwrap().payload, cached);
        client.trust = original;
        let prior = fs::read(&client.path).unwrap();

        // Fresh PC: admin entry is usable even without a local device worker.
        // Perform actual headless user actions against the protected loopback DB.
        let credential = Zeroizing::new(Server::call(
            &server.executable, &server.root,
            &["issue-customer-admin", "qa-client", &(wall_now()+3600).to_string()],
        ));
        let mut admin_panel = Panel {
            initialized: true, trust: Some(server.trust()), status: Some(Status::NotRegistered),
            ..Default::default()
        };
        let admin_ctx = crate::ui_test_support::test_context();
        let admin_paint = |panel: &mut Panel, events: Vec<eframe::egui::Event>| {
            admin_ctx.run(eframe::egui::RawInput { screen_rect: Some(area), events, ..Default::default() }, |ctx| {
                crate::overlay::begin_frame(ctx);
                panel.show(ctx, area);
                crate::overlay::finish_frame(ctx);
            })
        };
        let click = |panel: &mut Panel, label: &str| {
            let _ = admin_paint(panel, vec![]);
            let output = admin_paint(panel, vec![]);
            let rects = crate::ui_test_support::painted_text_rects(&output, label);
            assert_eq!(rects.len(), 1, "missing or ambiguous action: {label}");
            let pos = rects[0].0.center();
            let pointer = |pressed| eframe::egui::Event::PointerButton { pos,
                button: eframe::egui::PointerButton::Primary, pressed, modifiers: eframe::egui::Modifiers::NONE };
            let _ = admin_paint(panel, vec![eframe::egui::Event::PointerMoved(pos), pointer(true)]);
            let _ = admin_paint(panel, vec![pointer(false)]);
        };
        click(&mut admin_panel, "고객사 PC 관리");
        assert!(admin_panel.admin.opened);
        admin_panel.admin.credential = Zeroizing::new(credential.to_string());
        let masked = admin_paint(&mut admin_panel, vec![]);
        assert!(crate::ui_test_support::painted_text_rects(&masked, &credential).is_empty());
        click(&mut admin_panel, "PC 목록 확인");
        let deadline = Instant::now() + Duration::from_secs(15);
        while admin_panel.admin.job.is_some() && Instant::now() < deadline {
            let _ = admin_paint(&mut admin_panel, vec![]);
            std::thread::sleep(Duration::from_millis(25));
        }
        let devices = admin_panel.admin.devices.as_ref().expect("scoped list");
        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].device_id, grant.device_id);
        assert_eq!(devices[0].state, AdminDeviceState::Active);
        // Click the actual shared dropdown trigger and option instead of
        // assigning the selected device in test state.
        let click_role = |panel: &mut Panel, role: &str| {
            crate::ui_test_support::begin_component_geometry();
            let _ = admin_paint(panel, vec![]);
            let trace = crate::ui_test_support::finish_component_geometry(area);
            let matches: Vec<_> = trace.iter().filter(|sample| sample.role == role).collect();
            assert_eq!(matches.len(),1,"missing or ambiguous shared control {role}");
            let target = matches[0].control_hit_rect().unwrap().intersect(matches[0].clip);
            assert!(target.is_positive());
            let pos = target.center();
            let pointer = |pressed| eframe::egui::Event::PointerButton { pos,
                button: eframe::egui::PointerButton::Primary, pressed, modifiers: eframe::egui::Modifiers::NONE };
            let _ = admin_paint(panel, vec![eframe::egui::Event::PointerMoved(pos), pointer(true)]);
            let _ = admin_paint(panel, vec![pointer(false)]);
        };
        click_role(&mut admin_panel, "dropdown");
        click_role(&mut admin_panel, "dropdown option");
        assert_eq!(admin_panel.admin.selected,grant.device_id);
        click(&mut admin_panel, "PC 교체");
        assert!(admin_panel.admin.confirm);
        click(&mut admin_panel, "취소");
        assert!(admin_panel.admin.pending.is_none());
        assert!(!admin_panel.admin.confirm);
        click(&mut admin_panel, "PC 교체");
        click(&mut admin_panel, "교체 확정");
        let deadline = Instant::now() + Duration::from_secs(25);
        while admin_panel.admin.job.is_some() && Instant::now() < deadline {
            let _ = admin_paint(&mut admin_panel, vec![]);
            std::thread::sleep(Duration::from_millis(25));
        }
        let pending = admin_panel.admin.pending.as_ref().expect("replacement request");
        assert!(pending.expires.is_some_and(|t| t > wall_now() && t <= wall_now()+900));
        let registration_key = Zeroizing::new(pending.token.to_string());
        let digest = pending.request().unwrap().registration_digest;
        // Same token retry after a lost response; never revoke another device.
        admin_panel.admin.pending.as_mut().unwrap().expires = None;
        click(&mut admin_panel, "같은 요청 다시 확인");
        let deadline = Instant::now() + Duration::from_secs(25);
        while admin_panel.admin.job.is_some() && Instant::now() < deadline {
            let _ = admin_paint(&mut admin_panel, vec![]);
            std::thread::sleep(Duration::from_millis(25));
        }
        assert_eq!(admin_panel.admin.pending.as_ref().unwrap().request().unwrap().registration_digest, digest);
        let mut replacement = Client::open(&f.0.join("replacement"), server.trust()).unwrap();
        replacement.register(&registration_key).unwrap();
        assert_eq!(replacement.status(), Status::Valid);
        // Even a successful replay cannot expose a consumed key as usable.
        click(&mut admin_panel, "등록 상태 확인");
        let deadline = Instant::now() + Duration::from_secs(25);
        while admin_panel.admin.job.is_some() && Instant::now() < deadline {
            let _ = admin_paint(&mut admin_panel, vec![]);
            std::thread::sleep(Duration::from_millis(25));
        }
        assert!(admin_panel.admin.pending.is_none());
        let list = admin_panel.admin.devices.as_ref().unwrap();
        assert!(list.iter().any(|row| row.device_id == grant.device_id && row.state == AdminDeviceState::ReplacementConsumed));
        assert!(list.iter().any(|row| row.device_id == replacement.grant.as_ref().unwrap().device_id && row.state == AdminDeviceState::Active));
        assert_eq!(client.status(), Status::Valid); // old offline grant still signed
        // System settings entry uses this same request signal; active view
        // must open administration even when registration popup is dismissed.
        admin_panel.admin = AdminPanel::default();
        admin_panel.status = Some(Status::Valid);
        admin_panel.dismissed = true;
        Panel::request_admin(&admin_ctx);
        let narrow = eframe::egui::Rect::from_min_size(eframe::egui::Pos2::ZERO,eframe::egui::vec2(1280.0,720.0));
        let _ = admin_ctx.run(eframe::egui::RawInput {screen_rect:Some(narrow),..Default::default()},|ctx| {
            crate::overlay::begin_frame(ctx);
            admin_panel.show(ctx,narrow);
            crate::overlay::finish_frame(ctx);
        });
        assert!(admin_panel.admin.opened);
        assert!(admin_panel.admin.credential.is_empty());
        server.revoke(&replacement.grant.as_ref().unwrap().device_id);
        client.renew().unwrap();
        assert_eq!(client.status(), Status::Denied);
        server.stop();
        assert!(client.renew().is_err());
        assert_eq!(client.status(), Status::Denied);
        drop(client);
        let mut client = Client::open(&dir, server.trust()).unwrap();
        assert_eq!(client.status(), Status::Denied);
        // Emulate interruption between the journal and primary commit:
        // only the deliberately synthetic former cache is restored.
        let pending = client.path.with_file_name("denial-pending.dat");
        write_record(&pending, &client.record).unwrap();
        let path = client.path.clone();
        // Drop first; normal shutdown itself persists current state.
        drop(client);
        fs::write(&path, prior).unwrap();
        let mut client = Client::open(&dir, server.trust()).unwrap();
        assert_eq!(client.status(), Status::Denied);
        assert!(!pending.exists());
    }
    #[test]
    fn license_client_unconfigured_panel_stays_disabled() {
        if option_env!("ASTERISM_LICENSE_ENDPOINT").is_none()
            && option_env!("ASTERISM_LICENSE_PUBLIC_KEY").is_none()
        {
            let mut panel = Panel::default();
            panel.initialize();
            assert!(panel.worker.is_none());
            assert!(panel.status.is_none());
            assert!(!Panel::configured());
        }
        let key=wire::encode(&[7u8;32]);
        assert!(Panel::trust_from_config("https://example.invalid/",&key).is_some());
        assert!(Panel::trust_from_config("http://example.invalid/",&key).is_none());
        assert!(Panel::trust_from_config("https://user@example.invalid/",&key).is_none());
        assert!(Panel::trust_from_config("https://example.invalid/other",&key).is_none());
    }
    #[test]
    fn license_client_rejects_forgery_and_clock_rollback() {
        let f = Fixture::new();
        let doc = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
        let signer = Ed25519KeyPair::from_pkcs8(doc.as_ref()).unwrap();
        let trust = Trust::new(
            "https://example.invalid/",
            signer.public_key().as_ref().try_into().unwrap(),
        )
        .unwrap();
        let mut client = Client::open(&f.0.join("client"), trust.clone()).unwrap();
        let now = wall_now();
        let nonce = wire::random_token().unwrap();
        let mut g = Grant {
            version: 1,
            key_id: wire::hash(signer.public_key().as_ref()),
            request_nonce: nonce.clone(),
            customer_id: "test".into(),
            device_id: "test".into(),
            device_key_digest: wire::hash(client.key.public_key().as_ref()),
            issued_at: now,
            valid_until: now + DAY,
            entitlements: vec![wire::Entitlement {
                module: "base".into(),
                valid_until: now + DAY,
            }],
            denial: None,
        };
        let signed = wire::sign_grant(&signer, &g).unwrap();
        assert!(client.accept(signed.clone(), "wrong", now).is_err());
        g.valid_until = now + 8 * DAY;
        g.entitlements[0].valid_until = g.valid_until;
        assert!(client
            .accept(wire::sign_grant(&signer, &g).unwrap(), &nonce, now)
            .is_err());
        client.accept(signed, &nonce, now).unwrap();
        assert_eq!(client.status(), Status::Valid);
        assert_eq!(client.status_at(now + DAY - 1), Status::Valid);
        assert_eq!(client.status_at(now + DAY), Status::Expired);
        client.observe(now - 60);
        assert_eq!(client.status(), Status::ClockInvalid);
        client.observe(now + DAY + 1);
        drop(client);
        let mut client = Client::open(&f.0.join("client"), trust).unwrap();
        assert_eq!(client.status(), Status::ClockInvalid);
        assert!(client.should_renew());
    }
}
