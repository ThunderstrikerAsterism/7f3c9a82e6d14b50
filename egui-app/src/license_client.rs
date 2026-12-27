//! LIC-03: isolated client credentials, verification and renewal. No ERP mutations.
#[allow(dead_code)]
#[path = "../../crates/asterism-license-server/src/protocol.rs"]
mod wire;
#[path = "license_trust_config.rs"]
mod trust_config;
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
    ReleasePending,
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
    #[serde(default)]
    device_name: Option<String>,
    #[serde(default)]
    release_pending: bool,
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
    #[cfg(any(test, debug_assertions))]
    test_root: Option<reqwest::Certificate>,
}
impl Trust {
    pub(crate) fn new(endpoint: &str, public_key: [u8; 32]) -> Result<Self, &'static str> {
        let url = trust_config::endpoint(endpoint, cfg!(test))?;
        Ok(Self {
            endpoint: url,
            public_key,
            #[cfg(any(test, debug_assertions))]
            test_root: None,
        })
    }
    fn http_client(&self) -> Result<reqwest::blocking::Client, &'static str> {
        let builder = reqwest::blocking::Client::builder()
            .connect_timeout(Duration::from_secs(4))
            .timeout(Duration::from_secs(10))
            .redirect(reqwest::redirect::Policy::none());
        #[cfg(any(test, debug_assertions))]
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
                    device_name: None,
                    release_pending: false,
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
        if self.record.release_pending { return Status::ReleasePending; }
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
        !self.record.release_pending && self.grant
            .as_ref()
            .is_some_and(|g| self.clock_invalid || now >= g.issued_at.saturating_add(DAY))
            && self
                .last_attempt
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(900))
    }
    #[cfg(all(test, windows))]
    fn register(&mut self, token: &str) -> Result<(), &'static str> {
        self.register_named(token, "test PC")
    }
    pub(crate) fn register_named(&mut self, token: &str, name: &str) -> Result<(), &'static str> {
        if self.grant.is_some() || self.record.release_pending {
            return Err("already_registered");
        }
        if !wire::valid_device_name(name) { return Err("invalid_device_name"); }
        self.record.device_name = Some(name.to_owned());
        write_record(&self.path, &self.record)?;
        self.exchange(Operation::RegisterCustomer, Some(token), Some(name))
    }
    /// Restrict locally before sending. A lost response or restart leaves a
    /// durable pending state; only a signed denial lets us reset the device.
    fn release(&mut self) -> Result<(), &'static str> {
        if self.grant.is_none() { return Err("not_registered"); }
        self.record.release_pending = true;
        crate::license_access::report(None);
        write_record(&self.path, &self.record)?;
        self.exchange(Operation::Release, None, None)?;
        if self.grant.as_ref().and_then(|g|g.denial.as_deref()) != Some("device_revoked") {
            return Err("invalid_release_receipt");
        }
        let new_key = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).map_err(|_|"random_unavailable")?;
        let signer = Ed25519KeyPair::from_pkcs8(new_key.as_ref()).map_err(|_|"credential_key_invalid")?;
        let record = Record {
            version: 1, key: new_key.as_ref().to_vec(), signed: None,
            max_seen: self.record.max_seen, server_ahead: self.record.server_ahead,
            device_name: None, release_pending: false,
        };
        write_record(&self.path,&record)?;
        self.record = record;
        self.key = signer;
        self.grant = None;
        self.last_attempt = None;
        Ok(())
    }
    pub(crate) fn renew(&mut self) -> Result<(), &'static str> {
        if self.grant.is_none() {
            return Err("not_registered");
        }
        if self.record.release_pending { return Err("release_pending"); }
        self.exchange(Operation::Renew, None, None)
    }
    fn exchange(&mut self, operation: Operation, token: Option<&str>, name: Option<&str>) -> Result<(), &'static str> {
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
        let proof = wire::proof_message_named(operation, &public_key, &challenge.nonce, &digest, name);
        let mut request = wire::ProofRequest {
            operation,
            public_key,
            nonce: challenge.nonce.clone(),
            signature: wire::encode(self.key.sign(&proof).as_ref()),
            registration_key: token.map(str::to_owned),
            device_name: name.map(str::to_owned),
        };
        let response: Result<SignedGrant, _> = post(&http, &self.trust, "v1/prove", &request);
        if let Some(token) = request.registration_key.as_mut() {
            token.zeroize();
        }
        let response = response?;
        if operation == Operation::Release {
            let digest=wire::hash(self.key.public_key().as_ref());
            let receipt=validate_grant(&self.trust,&response,&digest)?;
            if receipt.denial.as_deref()!=Some("device_revoked") {return Err("invalid_release_receipt");}
        }
        self.accept(response, &challenge.nonce, wall_now())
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


// A dedicated worker owns the private key and blocking HTTP client. The UI
// polls only a bounded status channel; no networking or DPAPI on the UI thread.
enum Command {
    Register(Zeroizing<String>, String),
    Refresh,
    Release,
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
            let initial = (client.report_access(), false, client.record.device_name.clone());
            if updates.send(initial.clone()).is_err() { return; }
            let mut previous = Some(initial);
            #[cfg(debug_assertions)]
            if Panel::developer_license() && client.grant.is_none() && !client.record.release_pending {
                if let Some(path)=std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
                    .map(|p|p.join("AsterismLicenseDevAuthority").join("provision.dat")) {
                    // DEV-only, one-shot protected provisioning; server proof
                    // and slot limits are exactly the normal registration path.
                    if let Ok(blob)=fs::read(&path) {
                        if let Ok(clear)=dpapi(&blob,false) {
                            if let Ok(token)=std::str::from_utf8(&clear) {
                                // Consume only the local DEV provisioning request before use,
                                // so a deliberately released PC never silently reactivates.
                                // The operator's DPAPI-protected customer key is retained separately.
                                let result=if fs::remove_file(&path).is_ok() {
                                    client.register_named(token,"DEV desktop")
                                } else { Err("dev_provision_consume_failed") };
                                let report=(client.report_access(),result.is_err(),client.record.device_name.clone());
                                if updates.send(report.clone()).is_err(){return;}
                                previous=Some(report);
                            }
                        }
                    }
                }
            }
            loop {
                let mut failed = previous.as_ref().is_some_and(|(_, failed, _)| *failed);
                let mut completed = false;
                match commands.recv_timeout(Duration::from_secs(1)) {
                    Ok(Command::Register(token, name)) => {
                        completed = true;
                        failed = client.register_named(&token,&name).is_err();
                    }
                    Ok(Command::Release) => {
                        completed = true;
                        failed = client.release().is_err();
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
                let report = (client.report_access(), failed, client.record.device_name.clone());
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
    current_device: Option<String>,
    device_name: String,
    manual: bool,
    release_confirm: bool,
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
            current_device: None,
            device_name: String::new(),
            manual: false,
            release_confirm: false,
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
            (None, None) if option_env!("ASTERISM_LICENSE_REQUIRED").is_none() => return,
            (Some(endpoint), Some(key)) => {
                let trust = Self::trust_from_config(endpoint,key);
                let dir = std::env::var_os("LOCALAPPDATA")
                    .map(PathBuf::from)
                    .filter(|p| p.is_absolute())
                    .map(|p| p.join(if Self::developer_license() {"AsterismLicenseDev"} else {"AsterismLicense"}));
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
        let trust=Trust::new(endpoint,trust_config::public_key(key).ok()?).ok()?;
        #[cfg(debug_assertions)]
        {
            if Self::developer_license() {
                if trust.endpoint.scheme()!="https"||trust.endpoint.host_str()!=Some("127.0.0.1"){return None;}
                let path=std::env::var_os("LOCALAPPDATA").map(PathBuf::from)?.join("AsterismLicenseDevAuthority").join("tls").join("ca.pem");
                let mut trust=trust;
                trust.test_root=Some(reqwest::Certificate::from_pem(&fs::read(path).ok()?).ok()?);
                return Some(trust);
            }
        }
        Some(trust)
    }
    fn developer_license()->bool {
        cfg!(debug_assertions) && option_env!("ASTERISM_LICENSE_DEV").is_some()
    }
    pub(crate) fn configured() -> bool {
        match (option_env!("ASTERISM_LICENSE_ENDPOINT"),option_env!("ASTERISM_LICENSE_PUBLIC_KEY")) {
            (Some(endpoint),Some(key)) => Self::trust_from_config(endpoint,key).is_some(),
            _ => false,
        }
    }
    pub(crate) fn request_management(ctx: &eframe::egui::Context) {
        ctx.data_mut(|data| data.insert_temp(eframe::egui::Id::new("license-current-request"), true));
    }
    fn status_label(status: Status) -> &'static str {
        match status {
            Status::NotRegistered => "미등록",
            Status::Expired => "이용기간 만료",
            Status::Denied => "이용 중지",
            Status::ReleasePending => "인증 해제 확인 필요",
            Status::ClockInvalid => "PC 날짜/시간 확인",
            Status::Unavailable => "인증 정보 확인 실패",
            Status::Valid => "인증 완료",
        }
    }
    pub(crate) fn settings_summary(ctx: &eframe::egui::Context) -> (&'static str, Option<String>, bool) {
        ctx.data(|data| data.get_temp(eframe::egui::Id::new("license-current-summary"))).unwrap_or_else(|| (
            if Self::configured() { "인증 확인 중" } else { "미설정" },None,false
        ))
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
        let label=self.status.map(Self::status_label).unwrap_or_else(|| if self.worker.is_some() {"인증 확인 중"} else {"미설정"});
        let summary=(label,self.current_device.clone(),self.worker.is_some()&&!self.busy);
        ctx.data_mut(|data|data.insert_temp(eframe::egui::Id::new("license-current-summary"),summary));
        let requested = ctx.data_mut(|data| data.remove_temp::<bool>(eframe::egui::Id::new("license-current-request"))).unwrap_or(false);
        if requested && self.worker.is_some() && !self.busy { self.dismissed=false; self.manual=true; }
        if self.dismissed || self.status.is_none(){return;}
        let status=self.status.unwrap();
        let restart=status==Status::Valid&&crate::license_access::maintenance_restart_required();
        if status==Status::Valid&&!restart&&!self.manual{return;}
        let mut submit = false;
        let mut close = false;
        let mut release = false;
        let title = if restart{"라이선스 인증 완료"}else if self.manual {"라이선스"} else {"라이선스 등록"};
        crate::popup::show_decision_window(ctx, title, "license-registration", area, |ui| {
            crate::popup::decision_workspace(ui, |decision| {
                close = decision.header(title, if restart{"닫기"}else{"나중에"}, !self.busy);
                decision.body(|ui| {
                    if restart{
                        ui.add(eframe::egui::Label::new(crate::typography::body(crate::license_access::RESTART_REQUIRED)).wrap());
                        return;
                    }
                    let preferred = crate::popup::measured_form_label_width(
                        ui.ctx(), ["해제 후", "다른 PC", "인증 상태", "장치 이름", "라이선스 키", "진행 상태"], false,
                    );
                    crate::popup::measured_form_grid(ui, preferred, 60.0, |ui| {
                        let status_label = Self::status_label(status);
                        if self.release_confirm || status==Status::ReleasePending {
                            crate::popup::modal_grid_row(ui,"해제 후",|row| {
                                crate::ui_primitives::form_value(row,"신규 등록과 수정 제한");
                            });
                            crate::popup::modal_grid_row(ui,"다른 PC",|row| {
                                crate::ui_primitives::form_value(row,"변경 없음");
                            });
                        }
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
                        crate::popup::modal_grid_row(ui, "인증 상태", |row| {
                            crate::ui_primitives::form_value(row,status_label);
                        });
                        if status == Status::NotRegistered {
                            crate::popup::modal_grid_row(ui, "장치 이름", |row| {
                                let width=row.available_width().max(1.0);
                                let edit=crate::input::form_singleline_editor(row,&mut self.device_name,crate::typography::input_control_font(),width,
                                    eframe::egui::Align::LEFT).char_limit(64);
                                crate::input::allocate_singleline_field(row,eframe::egui::vec2(width,crate::theme::INPUT_HEIGHT),edit,Some(!self.busy));
                            });
                            crate::popup::modal_grid_row(ui, "라이선스 키", |row| {
                                let width = row.available_width().max(1.0);
                                let edit = crate::input::form_singleline_editor(
                                    row, &mut *self.token,
                                    crate::typography::input_control_font(),
                                    width,
                                    eframe::egui::Align::LEFT,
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
                        if status != Status::NotRegistered {
                            if let Some(name)=self.current_device.as_deref() {
                                crate::popup::modal_grid_row(ui,"장치 이름",|row| {
                                    crate::ui_primitives::form_value(row,name);
                                });
                            }
                        }
                        crate::popup::modal_grid_row(ui, "진행 상태", |row| {
                            crate::ui_primitives::form_value(row,progress);
                        });
                    });
                });
                decision.actions(|ui| {
                    if restart{
                        if crate::button::action(ui,"확인",crate::theme::ButtonRole::Primary,true).clicked(){close=true;}
                        return;
                    }
                    if status==Status::ReleasePending {
                        release=crate::button::action(ui,"해제 다시 확인",crate::theme::ButtonRole::Primary,!self.busy&&self.worker.is_some()).clicked();
                        return;
                    }
                    if self.release_confirm {
                        if crate::button::action(ui,"취소",crate::theme::ButtonRole::Standard,!self.busy).clicked(){self.release_confirm=false;}
                        release=crate::button::action(ui,"인증 해제",crate::theme::ButtonRole::Primary,!self.busy&&self.worker.is_some()).clicked();
                        return;
                    }
                    if self.manual && matches!(status,Status::Valid|Status::Expired|Status::Denied) {
                        if crate::button::action(ui,"이 PC 인증 해제",crate::theme::ButtonRole::Standard,!self.busy&&self.worker.is_some()).clicked(){self.release_confirm=true;}
                        if status==Status::Valid{return;}
                    }
                    let label = if status == Status::NotRegistered { "등록" } else { "다시 인증" };
                    let enabled = self.worker.is_some()
                        && !self.busy
                        && (status != Status::NotRegistered
                            || (wire::decode_exact(self.token.trim(), 32).is_ok() && wire::valid_device_name(self.device_name.trim())))
                        && status != Status::Unavailable;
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
        if close {
            self.dismissed = true;
            self.manual=false;
            self.release_confirm=false;
            self.token.zeroize();
        }
        if release {
            if let Some(w)=self.worker.as_ref(){
                if w.tx.try_send(Command::Release).is_ok(){
                    self.busy=true;
                    self.release_confirm=false;
                    self.failed=false;
                }
            }
        }
        if submit {
            if let Some(w) = self.worker.as_ref() {
                let cmd = if status == Status::NotRegistered {
                    Command::Register(Zeroizing::new(self.token.trim().to_owned()), self.device_name.trim().to_owned())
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
                &["issue-customer-key", "qa-client"],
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
        for (t, expected) in [
            (trust("127.0.0.1", ports[0], false), "network_unavailable"),
            (trust("localhost", ports[0], true), "network_unavailable"),
            (trust("127.0.0.1", ports[1], true), "server_rejected"),
        ] {
            let mut client = Client::open(&dir, t.clone()).unwrap();
            assert_eq!(client.register(&server.token), Err(expected));
            assert_eq!(client.status(), Status::NotRegistered);
        }
        let t = trust("127.0.0.1", ports[0], true);
        let mut client = Client::open(&dir, t.clone()).unwrap();
        client.register(&server.token).unwrap();
        let device = client.grant.as_ref().unwrap().device_id.clone();
        assert_eq!(client.status(), Status::Valid);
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
        assert!(panel.token.is_empty()&&panel.device_name.is_empty());
        let _ = paint(&mut panel, vec![]);
        crate::ui_test_support::begin_component_geometry();
        let blank = paint(&mut panel, vec![]);
        let geometry = crate::ui_test_support::finish_component_geometry(area);
        fn assert_form_pairs(output:&eframe::egui::FullOutput,area:eframe::egui::Rect,pairs:&[(&str,&str)]){
            let painted=crate::ui_test_support::painted_labels(output,area);
            for &(caption,value) in pairs{
                let caption=painted.iter().find(|sample|sample.text==caption).expect("painted status caption");
                let value=painted.iter().find(|sample|sample.text==value).expect("painted status value");
                assert_eq!(caption.font.as_ref().map(|f|f.size),Some(16.0));
                assert_eq!(value.font.as_ref().map(|f|f.size),Some(16.0));
                let delta=caption.baseline-value.baseline;
                println!("license status font baselines {} / {}: delta {delta:.2}",caption.text,value.text);
                assert!(delta.abs()<=1.0,"actual license status font baselines differ: {delta}");
            }
        }
        assert_form_pairs(&blank,area,&[("\u{c778}\u{c99d} \u{c0c1}\u{d0dc}","\u{bbf8}\u{b4f1}\u{b85d}"),("\u{c9c4}\u{d589} \u{c0c1}\u{d0dc}","\u{b300}\u{ae30}")]);
        let mut inputs: Vec<_> = geometry.iter().filter(|sample| sample.role == "input").collect();
        inputs.sort_by(|a,b| a.rect.top().total_cmp(&b.rect.top()));
        assert_eq!(inputs.len(), 2, "registration form must render two shared inputs");
        assert!((inputs[0].rect.left()-inputs[1].rect.left()).abs() <= 0.5,
            "license registration input columns differ: {:?}",inputs);
        assert!((inputs[0].rect.right()-inputs[1].rect.right()).abs() <= 0.5,
            "license registration input widths differ: {:?}",inputs);
        let dividers: Vec<_> = geometry.iter().filter(|sample| sample.role == "editor grid divider").collect();
        assert!(!dividers.is_empty(), "registration form omitted the shared divider");
        let divider_left = dividers[0].rect.left();
        assert!(dividers.iter().all(|sample| (sample.rect.left()-divider_left).abs() <= 0.5),
            "registration form divider columns differ: {:?}",dividers);
        for input in &inputs {
            assert!(dividers.iter().any(|sample| sample.rect.right() < input.rect.left()
                && sample.rect.top() <= input.rect.center().y && sample.rect.bottom() >= input.rect.center().y),
                "shared divider did not span registration input row");
        }
        let blank_button = crate::ui_test_support::painted_text_rects(&blank, "등록");
        assert_eq!(blank_button.len(), 1);
        let blank_pos = blank_button[0].0.center();
        let blank_pointer = |pressed| eframe::egui::Event::PointerButton {
            pos: blank_pos, button: eframe::egui::PointerButton::Primary,
            pressed, modifiers: eframe::egui::Modifiers::NONE,
        };
        let _ = paint(&mut panel, vec![eframe::egui::Event::PointerMoved(blank_pos), blank_pointer(true)]);
        let _ = paint(&mut panel, vec![blank_pointer(false)]);
        assert!(!panel.busy, "both empty inputs must not submit");
        assert_eq!(panel.status, Some(Status::NotRegistered));
        // Follow the real registration fields instead of pre-populating the
        // panel state. Only the synthetic token generated in this fixture is used.
        use eframe::egui::{Event,Key,Modifiers,PointerButton,ImeEvent};
        let click_input=|panel:&mut Panel,pos:eframe::egui::Pos2|{
            let event=|pressed|Event::PointerButton{pos,button:PointerButton::Primary,pressed,modifiers:Modifiers::NONE};
            let _=paint(panel,vec![Event::PointerMoved(pos),event(true)]);
            let _=paint(panel,vec![event(false)]);
        };
        let key=|key,pressed,modifiers|Event::Key{key,physical_key:Some(key),pressed,repeat:false,modifiers};
        let ctrl=Modifiers{ctrl:true,command:true,..Modifiers::NONE};
        let key_id=inputs[1].control_id().expect("native masked registration input");
        click_input(&mut panel,inputs[1].rect.center());
        assert_eq!(ctx.memory(|m|m.focused()),Some(key_id));
        let pasted=paint(&mut panel,vec![Event::Paste(server.token.to_string())]);
        assert!(&*panel.token==&*server.token,"synthetic registration input must accept pasted value");
        assert!(crate::ui_test_support::painted_text_rects(&pasted,&server.token).is_empty(),"synthetic token rendered in clear text");
        let _=paint(&mut panel,vec![key(Key::A,true,ctrl)]);
        let copied=paint(&mut panel,vec![Event::Copy]);
        assert!(copied.platform_output.commands.iter().all(|command|!matches!(command,eframe::egui::OutputCommand::CopyText(_))),"masked registration field allowed copying");
        let _=paint(&mut panel,vec![key(Key::A,false,ctrl)]);
        let _=paint(&mut panel,vec![Event::PointerMoved(blank_pos),blank_pointer(true)]);
        let _=paint(&mut panel,vec![blank_pointer(false)]);
        assert!(!panel.busy,"blank device name must not submit even with valid key");
        let name_id=inputs[0].control_id().expect("native device name input");
        click_input(&mut panel,inputs[0].rect.center());
        assert_eq!(ctx.memory(|m|m.focused()),Some(name_id));
        let typed=paint(&mut panel,vec![Event::Text("a".into())]);
        let typed_upper=paint(&mut panel,vec![Event::Text("A".into())]);
        let preedit=paint(&mut panel,vec![Event::Ime(ImeEvent::Enabled),Event::Ime(ImeEvent::Preedit("\u{c800}".into()))]);
        let updated=paint(&mut panel,vec![Event::Ime(ImeEvent::Preedit("\u{c804}".into()))]);
        let committed=paint(&mut panel,vec![Event::Ime(ImeEvent::Commit("\u{c804}".into()))]);
        assert_eq!(panel.device_name,"aA\u{c804}");
        let cursor_y=typed.platform_output.ime.expect("device input caret").cursor_rect.top();
        for output in [&typed_upper,&preedit,&updated,&committed]{
            assert!((output.platform_output.ime.expect("stable native caret").cursor_rect.top()-cursor_y).abs()<=1.0,
                "actual registration caret shifted vertically");
            assert!(crate::ui_test_support::painted_text_rects(output,&server.token).is_empty());
        }
        let _=paint(&mut panel,vec![key(Key::A,true,ctrl)]);
        let _=paint(&mut panel,vec![Event::Paste("store".into())]);
        let _=paint(&mut panel,vec![key(Key::A,false,ctrl)]);
        assert_eq!(panel.device_name,"store");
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

        // Render the actual system card, click its real license action,
        // cancel once, confirm self-release, and register with the same key.
        let gateway=std::sync::Arc::new(crate::ui_test_support::PopupGeometryGateway{writable:false});
        let mut settings=crate::settings_view::SettingsView::geometry_fixture(gateway,ctx.clone(),0,true);
        let mut draw=|panel:&mut Panel,events:Vec<eframe::egui::Event>| {
            ctx.run(eframe::egui::RawInput{screen_rect:Some(area),events,..Default::default()},|ctx|{
                crate::overlay::begin_frame(ctx);
                eframe::egui::CentralPanel::default().show(ctx,|ui|settings.geometry_show_system(ui));
                panel.show(ctx,area);
                crate::overlay::finish_frame(ctx);
            })
        };
        fn click<F:FnMut(&mut Panel,Vec<eframe::egui::Event>)->eframe::egui::FullOutput>(draw:&mut F,panel:&mut Panel,label:&str) {
            let _=draw(panel,vec![]);
            let output=draw(panel,vec![]);
            let rows=crate::ui_test_support::painted_text_rects(&output,label);
            assert_eq!(rows.len(),1,"missing or ambiguous action: {label}");
            let pos=rows[0].0.center();
            let pointer=|pressed|eframe::egui::Event::PointerButton{pos,button:eframe::egui::PointerButton::Primary,pressed,modifiers:eframe::egui::Modifiers::NONE};
            let _=draw(panel,vec![eframe::egui::Event::PointerMoved(pos),pointer(true)]);
            let _=draw(panel,vec![pointer(false)]);
        }
        let output=draw(&mut panel,vec![]);
        assert!(!crate::ui_test_support::painted_text_rects(&output,"인증 완료").is_empty());
        assert!(crate::ui_test_support::painted_text_rects(&output,"고객사 PC 관리").is_empty());
        click(&mut draw,&mut panel,"라이선스");
        assert!(panel.manual);
        let _=paint(&mut panel,vec![]);
        let registered=paint(&mut panel,vec![]);
        assert_form_pairs(&registered,area,&[("\u{c778}\u{c99d} \u{c0c1}\u{d0dc}","\u{c778}\u{c99d} \u{c644}\u{b8cc}"),("\u{c7a5}\u{ce58} \u{c774}\u{b984}","store"),("\u{c9c4}\u{d589} \u{c0c1}\u{d0dc}","\u{b300}\u{ae30}")]);
        click(&mut draw,&mut panel,"이 PC 인증 해제");
        assert!(panel.release_confirm);
        let _=paint(&mut panel,vec![]);
        let release=paint(&mut panel,vec![]);
        assert_form_pairs(&release,area,&[("\u{d574}\u{c81c} \u{d6c4}","\u{c2e0}\u{addc} \u{b4f1}\u{b85d}\u{acfc} \u{c218}\u{c815} \u{c81c}\u{d55c}"),("\u{b2e4}\u{b978} PC","\u{bcc0}\u{acbd} \u{c5c6}\u{c74c}")]);
        click(&mut draw,&mut panel,"취소");
        assert!(!panel.release_confirm);
        assert_eq!(panel.status,Some(Status::Valid));
        click(&mut draw,&mut panel,"이 PC 인증 해제");
        click(&mut draw,&mut panel,"인증 해제");
        let deadline=Instant::now()+Duration::from_secs(15);
        while panel.status!=Some(Status::NotRegistered)&&Instant::now()<deadline {
            let _=draw(&mut panel,vec![]);
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(panel.status,Some(Status::NotRegistered));
        panel.token=Zeroizing::new(server.token.to_string());
        panel.device_name="store".into();
        // Draw just the existing registration modal for the registration action.
        let mut draw_registration=|panel:&mut Panel,events|paint(panel,events);
        click(&mut draw_registration,&mut panel,"등록");
        let deadline=Instant::now()+Duration::from_secs(15);
        while panel.status!=Some(Status::Valid)&&Instant::now()<deadline {
            let _=paint(&mut panel,vec![]);
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(panel.status,Some(Status::Valid));
        assert_eq!(panel.current_device.as_deref(),Some("store"));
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
        // The current device can release its slot; loss of connectivity is
        // fail-closed locally and the same proof can be retried after reopening.
        let original_trust=client.trust.clone();
        let offline=std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint=format!("http://{}/",offline.local_addr().unwrap());
        drop(offline);
        client.trust=Trust::new(&endpoint,server.key).unwrap();
        assert!(client.release().is_err());
        assert_eq!(client.status(),Status::ReleasePending);
        drop(client);
        let mut client=Client::open(&dir,original_trust).unwrap();
        assert_eq!(client.status(),Status::ReleasePending);
        client.release().unwrap();
        assert_eq!(client.status(),Status::NotRegistered);
        let mut replacement=Client::open(&f.0.join("replacement"),server.trust()).unwrap();
        replacement.register_named(&server.token,"factory").unwrap();
        assert_eq!(replacement.status(),Status::Valid);
        assert!(client.register_named(&server.token,"store").is_err());
        replacement.release().unwrap();
        client.register_named(&server.token,"store").unwrap();
        let prior=fs::read(&client.path).unwrap();
        server.revoke(&client.grant.as_ref().unwrap().device_id);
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
        if option_env!("ASTERISM_LICENSE_REQUIRED").is_none()
            && option_env!("ASTERISM_LICENSE_ENDPOINT").is_none()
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
