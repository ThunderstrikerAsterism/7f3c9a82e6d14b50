use asterism_license_server::{
    protocol::*,
    router,
    store::{now, Store},
};
use ring::{
    rand::SystemRandom,
    signature::{Ed25519KeyPair, KeyPair},
};
use std::{
    fs,
    io::{Read, Write},
    net::{SocketAddr, TcpStream},
    path::PathBuf,
    time::Duration,
};

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        Self(std::env::temp_dir().join(format!("asterism-license-test-{}", uuid::Uuid::new_v4())))
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
struct Device(Ed25519KeyPair);
impl Device {
    fn new() -> Self {
        let key = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
        Self(Ed25519KeyPair::from_pkcs8(key.as_ref()).unwrap())
    }
    fn public(&self) -> String {
        encode(self.0.public_key().as_ref())
    }
    fn challenge_request(&self, operation: Operation) -> ChallengeRequest {
        ChallengeRequest {
            operation,
            public_key: self.public(),
        }
    }
    fn request(
        &self,
        operation: Operation,
        challenge: &ChallengeResponse,
        token: Option<&str>,
    ) -> ProofRequest {
        let digest = token.map(|t| token_digest(t).unwrap()).unwrap_or_default();
        let public_key = self.public();
        let sig = self.0.sign(&proof_message(
            operation,
            &public_key,
            &challenge.nonce,
            &digest,
        ));
        ProofRequest {
            operation,
            public_key,
            nonce: challenge.nonce.clone(),
            signature: encode(sig.as_ref()),
            registration_key: token.map(str::to_owned),
        }
    }
    fn proof(
        &self,
        s: &mut Store,
        operation: Operation,
        token: Option<&str>,
        at: i64,
    ) -> ProofRequest {
        let challenge = s.challenge(self.challenge_request(operation), at).unwrap();
        self.request(operation, &challenge, token)
    }
    fn prove(
        &self,
        s: &mut Store,
        operation: Operation,
        token: Option<&str>,
        at: i64,
    ) -> Result<SignedGrant, &'static str> {
        let p = self.proof(s, operation, token, at);
        s.prove(p, at)
    }
}
fn grant(s: &Store, signed: &SignedGrant) -> Grant {
    verify_signed_grant(&decode_exact(&s.public_key(), 32).unwrap(), signed).unwrap()
}
fn setup(s: &mut Store, id: &str, limit: u32, at: i64) {
    s.create_customer(id, limit).unwrap();
    s.set_entitlement(id, BASE, "direct", at + 30 * 86400, true)
        .unwrap();
}

#[test]
fn registration_replay_slot_limit_signed_renewal_and_revoke() {
    let f = Fixture::new();
    let mut s = Store::init(&f.0).unwrap();
    let at = 1_800_000_000;
    setup(&mut s, "qa-company-a", 1, at);
    setup(&mut s, "qa-company-b", 1, at);
    s.set_entitlement(
        "qa-company-a",
        "cafe24",
        "platform-test",
        at + 3 * 86400,
        true,
    )
    .unwrap();
    let t = s.issue_key("qa-company-a", at + 3600, at).unwrap();
    let second = s.issue_key("qa-company-a", at + 3600, at).unwrap();
    let a = Device::new();
    let b = Device::new();
    let proof = a.proof(&mut s, Operation::Register, Some(&t), at);
    let replay = a.request(
        Operation::Register,
        &ChallengeResponse {
            nonce: proof.nonce.clone(),
            expires_at: at + 300,
        },
        Some(&t),
    );
    let signed = s.prove(proof, at).unwrap();
    let g = grant(&s, &signed);
    assert_eq!(g.customer_id, "qa-company-a");
    assert_eq!(g.device_key_digest, hash(a.0.public_key().as_ref()));
    assert_eq!(g.valid_until, at + GRACE_SECONDS);
    assert_eq!(
        g.entitlements,
        vec![
            Entitlement {
                module: BASE.into(),
                valid_until: at + GRACE_SECONDS
            },
            Entitlement {
                module: "cafe24".into(),
                valid_until: at + 3 * 86400
            }
        ]
    );
    assert_eq!(
        s.prove(replay, at).unwrap_err(),
        "invalid_or_replayed_challenge"
    );
    // Network response recovery by the same proven device is idempotent.
    let recovered = a
        .prove(&mut s, Operation::Register, Some(&t), at + 1)
        .unwrap();
    let same = grant(&s, &recovered);
    assert_eq!(g.device_id, same.device_id);
    assert_eq!(
        b.prove(&mut s, Operation::Register, Some(&t), at + 2)
            .unwrap_err(),
        "registration_key_used"
    );
    assert_eq!(
        b.prove(&mut s, Operation::Register, Some(&second), at + 3)
            .unwrap_err(),
        "pc_limit"
    );
    let other = s.issue_key("qa-company-b", at + 3600, at + 3).unwrap();
    assert_eq!(
        a.prove(&mut s, Operation::Register, Some(&other), at + 4)
            .unwrap_err(),
        "device_already_registered"
    );
    assert_eq!(
        s.revoke_device("qa-company-b", &g.device_id, at + 4)
            .unwrap_err(),
        "device_not_found_or_inactive"
    );
    let refreshed = a.prove(&mut s, Operation::Renew, None, at + 10).unwrap();
    assert_eq!(grant(&s, &refreshed).valid_until, at + 10 + GRACE_SECONDS);
    let mut forged = refreshed.clone();
    forged.signature = encode(&[0; 64]);
    assert!(verify_signed_grant(&decode_exact(&s.public_key(), 32).unwrap(), &forged).is_err());
    s.revoke_device("qa-company-a", &g.device_id, at + 20)
        .unwrap();
    let denied = a.prove(&mut s, Operation::Renew, None, at + 20).unwrap();
    assert_eq!(grant(&s, &denied).denial.as_deref(), Some("device_revoked"));
    let registered = b
        .prove(&mut s, Operation::Register, Some(&second), at + 21)
        .unwrap();
    assert_eq!(grant(&s, &registered).customer_id, "qa-company-a");
    assert_ne!(g.device_id, grant(&s, &registered).device_id);
    // No plaintext registration keys in the DB, including token journal.
    let c = rusqlite::Connection::open_with_flags(
        f.0.join("license.sqlite"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let stored: String = c
        .query_row(
            "SELECT digest FROM registration_keys WHERE digest=?1",
            [token_digest(&t).unwrap()],
            |r| r.get(0),
        )
        .unwrap();
    assert_ne!(stored, t);
}

#[test]
fn paid_expiry_clock_rollback_and_module_source_separation_survive_backup() {
    let f = Fixture::new();
    let backup = Fixture::new();
    let mut s = Store::init(&f.0).unwrap();
    let at = 1_800_000_000;
    setup(&mut s, "qa-company", 2, at);
    // Overlapping sources do not produce duplicate modules; paid date is
    // separate from last issued offline limit.
    s.set_entitlement("qa-company", BASE, "direct", at + 10, true)
        .unwrap();
    s.set_entitlement("qa-company", BASE, "platform-test", at + 100, true)
        .unwrap();
    s.set_entitlement("qa-company", "cafe24", "platform-test", at + 400, true)
        .unwrap();
    let key = s.issue_key("qa-company", at + 50, at).unwrap();
    let d = Device::new();
    let signed = d
        .prove(&mut s, Operation::Register, Some(&key), at)
        .unwrap();
    let g = grant(&s, &signed);
    assert_eq!(g.valid_until, at + 100);
    assert!(g.entitlements.iter().all(|m| m.valid_until <= at + 100));
    assert!(s
        .challenge(d.challenge_request(Operation::Renew), at - 1)
        .is_err());
    let pubkey = s.public_key();
    s.backup(&backup.0).unwrap();
    drop(s);
    let mut relocated = Store::open(&backup.0).unwrap();
    assert_eq!(relocated.public_key(), pubkey);
    let signed = d
        .prove(&mut relocated, Operation::Renew, None, at + 8)
        .unwrap();
    assert_eq!(grant(&relocated, &signed).device_id, g.device_id);
    relocated.set_customer("qa-company", false, 2).unwrap();
    let signed = d
        .prove(&mut relocated, Operation::Renew, None, at + 9)
        .unwrap();
    assert_eq!(
        grant(&relocated, &signed).denial.as_deref(),
        Some("customer_inactive")
    );
    relocated.set_customer("qa-company", true, 2).unwrap();
    let signed = d
        .prove(&mut relocated, Operation::Renew, None, at + 100)
        .unwrap();
    let denied = grant(&relocated, &signed);
    assert_eq!(denied.denial.as_deref(), Some("base_inactive"));
    assert!(denied.entitlements.is_empty());
    assert_eq!(denied.valid_until, denied.issued_at);
    assert!(Store::init(&backup.0).is_err());
}

#[test]
fn forged_device_proof_expired_key_and_expired_challenge_do_not_register() {
    let f = Fixture::new();
    let mut s = Store::init(&f.0).unwrap();
    let at = 1_800_000_000;
    setup(&mut s, "qa-company", 1, at);
    let d = Device::new();
    let wrong = Device::new();
    let t = s.issue_key("qa-company", at + 2, at).unwrap();
    let challenge = s
        .challenge(d.challenge_request(Operation::Register), at)
        .unwrap();
    let mut p = d.request(Operation::Register, &challenge, Some(&t));
    p.signature = encode(wrong.0.sign(b"wrong").as_ref());
    assert_eq!(s.prove(p, at).unwrap_err(), "invalid_device_proof");
    assert_eq!(
        s.prove(d.request(Operation::Register, &challenge, Some(&t)), at + 2)
            .unwrap_err(),
        "invalid_registration_key"
    );
    let fresh = s.issue_key("qa-company", at + 1000, at + 2).unwrap();
    let challenge = s
        .challenge(d.challenge_request(Operation::Register), at + 3)
        .unwrap();
    assert_eq!(
        s.prove(
            d.request(Operation::Register, &challenge, Some(&fresh)),
            at + 3 + CHALLENGE_SECONDS
        )
        .unwrap_err(),
        "invalid_or_replayed_challenge"
    );
    assert!(d
        .prove(&mut s, Operation::Register, Some(&fresh), at + 310)
        .is_ok());
}

#[test]
fn simultaneous_registration_cannot_double_redeem_or_exceed_slot() {
    let f = Fixture::new();
    let mut s = Store::init(&f.0).unwrap();
    let at = 1_800_000_000;
    setup(&mut s, "qa-company", 1, at);
    let first = s.issue_key("qa-company", at + 1000, at).unwrap();
    let second = s.issue_key("qa-company", at + 1000, at).unwrap();
    let a = Device::new();
    let b = Device::new();
    let p = a.proof(&mut s, Operation::Register, Some(&first), at);
    let q = b.proof(&mut s, Operation::Register, Some(&second), at);
    drop(s);
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
    let run = |proof| {
        let path = f.0.clone();
        let gate = barrier.clone();
        std::thread::spawn(move || {
            let mut s = Store::open(&path).unwrap();
            gate.wait();
            s.prove(proof, at)
        })
    };
    let x = run(p);
    let y = run(q);
    let results = [x.join().unwrap(), y.join().unwrap()];
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    assert_eq!(
        results
            .iter()
            .filter(|r| r.as_ref().err() == Some(&"pc_limit"))
            .count(),
        1
    );
    let mut s = Store::open(&f.0).unwrap();
    // Same token race also cannot add a second PC even after limit expands.
    s.set_customer("qa-company", true, 3).unwrap();
    let t = s.issue_key("qa-company", at + 1000, at).unwrap();
    let c = Device::new();
    let d = Device::new();
    let p = c.proof(&mut s, Operation::Register, Some(&t), at);
    let q = d.proof(&mut s, Operation::Register, Some(&t), at);
    drop(s);
    let x = run(p);
    let y = run(q);
    let results = [x.join().unwrap(), y.join().unwrap()];
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    assert_eq!(
        results
            .iter()
            .filter(|r| r.as_ref().err() == Some(&"registration_key_used"))
            .count(),
        1
    );
}

fn post<T: serde::Serialize>(addr: SocketAddr, path: &str, body: &T) -> (u16, String) {
    post_auth(addr, path, body, None)
}
fn post_auth<T: serde::Serialize>(
    addr: SocketAddr,
    path: &str,
    body: &T,
    credential: Option<&str>,
) -> (u16, String) {
    let body = serde_json::to_string(body).unwrap();
    let auth = credential
        .map(|t| format!("Authorization: Bearer {t}\r\n"))
        .unwrap_or_default();
    let mut c = TcpStream::connect_timeout(&addr, Duration::from_secs(5)).unwrap();
    c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    write!(c,"POST {path} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\n{auth}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
    let mut response = String::new();
    c.read_to_string(&mut response).unwrap();
    let (header, body) = response.split_once("\r\n\r\n").unwrap();
    let status = header.split_whitespace().nth(1).unwrap().parse().unwrap();
    (status, body.to_owned())
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn loopback_http_real_registration_and_renewal_no_admin_route() {
    let f = Fixture::new();
    let mut s = Store::init(&f.0).unwrap();
    let at = now().unwrap();
    setup(&mut s, "qa-http", 1, at);
    let t = s.issue_key("qa-http", at + 600, at).unwrap();
    let pubkey = decode_exact(&s.public_key(), 32).unwrap();
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();
    let worker = tokio::spawn(async move { axum::serve(listener, router(s)).await.unwrap() });
    tokio::task::spawn_blocking(move || {
        let d = Device::new();
        let mut registered = None;
        for operation in [Operation::Register, Operation::Renew] {
            let (status, body) = post(addr, "/v1/challenge", &d.challenge_request(operation));
            assert_eq!(status, 200);
            let challenge: ChallengeResponse = serde_json::from_str(&body).unwrap();
            let request = d.request(
                operation,
                &challenge,
                (operation == Operation::Register).then_some(t.as_str()),
            );
            let (status, body) = post(addr, "/v1/prove", &request);
            assert_eq!(status, 200, "{body}");
            let signed: SignedGrant = serde_json::from_str(&body).unwrap();
            let g = verify_signed_grant(&pubkey, &signed).unwrap();
            assert_eq!(g.request_nonce, challenge.nonce);
            assert_eq!(g.customer_id, "qa-http");
            assert!(g.denial.is_none());
            if let Some(before) = registered {
                assert_eq!(g.device_id, before);
            }
            registered = Some(g.device_id);
            let (status, _) = post(addr, "/v1/prove", &request);
            assert_eq!(status, 401);
        }
        assert_eq!(post(addr, "/admin", &serde_json::json!({})).0, 404);
        assert_eq!(
            post(
                addr,
                "/v1/prove",
                &serde_json::json!({"oversized":"x".repeat(5000)})
            )
            .0,
            413
        );
    })
    .await
    .unwrap();
    worker.abort();
    let _ = worker.await;
}

#[test]
fn mismatched_signing_key_and_nonempty_initialization_are_rejected() {
    let a = Fixture::new();
    let b = Fixture::new();
    let unrelated = Fixture::new();
    let first = Store::init(&a.0).unwrap();
    let second = Store::init(&b.0).unwrap();
    assert_ne!(first.public_key(), second.public_key());
    drop(first);
    drop(second);
    // Only synthetic keys in temporary protected fixtures.
    fs::copy(b.0.join("signing-key.pk8"), a.0.join("signing-key.pk8")).unwrap();
    assert_eq!(Store::open(&a.0).err(), Some("database_key_mismatch"));
    fs::create_dir(&unrelated.0).unwrap();
    fs::write(unrelated.0.join("unrelated.txt"), "keep").unwrap();
    assert_eq!(Store::init(&unrelated.0).err(), Some("directory_not_empty"));
    assert_eq!(
        fs::read_to_string(unrelated.0.join("unrelated.txt")).unwrap(),
        "keep"
    );
    assert!(!unrelated.0.join("license.sqlite").exists());
}

#[test]
fn operator_inventory_and_atomic_replacement_preserve_scope_and_grant_boundary() {
    let f = Fixture::new();
    let mut s = Store::init(&f.0).unwrap();
    let at = 1_800_000_000;
    setup(&mut s, "qa-company-a", 1, at);
    setup(&mut s, "qa-company-b", 1, at);
    let a = Device::new();
    let b = Device::new();
    let token = s.issue_key("qa-company-a", at + 3600, at).unwrap();
    let old = a
        .prove(&mut s, Operation::Register, Some(&token), at)
        .unwrap();
    let old_grant = grant(&s, &old);
    let other = s.issue_key("qa-company-b", at + 3600, at).unwrap();
    let other_signed = b
        .prove(&mut s, Operation::Register, Some(&other), at)
        .unwrap();
    let other_grant = grant(&s, &other_signed);
    assert_eq!(s.customers().unwrap().len(), 2);
    let before_a = s.customer_devices("qa-company-a").unwrap();
    let before_b = s.customer_devices("qa-company-b").unwrap();
    assert_eq!(before_a.len(), 1);
    assert_eq!(before_a[0].device_id, old_grant.device_id);
    assert_eq!(before_b[0].device_id, other_grant.device_id);
    assert_eq!(
        s.replace_device("qa-company-b", &old_grant.device_id, at + 3600, at + 1),
        Err("device_not_found_or_inactive")
    );
    assert_eq!(
        s.replace_device("qa-company-a", &old_grant.device_id, at, at + 1),
        Err("invalid_expiry")
    );
    s.set_customer("qa-company-a", false, 1).unwrap();
    assert_eq!(
        s.replace_device("qa-company-a", &old_grant.device_id, at + 3600, at + 1),
        Err("customer_inactive")
    );
    assert_eq!(s.customer_devices("qa-company-a").unwrap(), before_a);
    assert_eq!(s.customer_devices("qa-company-b").unwrap(), before_b);
    s.set_customer("qa-company-a", true, 1).unwrap();
    // Simulate a storage failure after revoke and before issuing the new key:
    // the old active device must survive the whole rolled-back transaction.
    let probe = rusqlite::Connection::open(f.0.join("license.sqlite")).unwrap();
    probe.execute_batch("CREATE TRIGGER reject_new_key BEFORE INSERT ON registration_keys BEGIN SELECT RAISE(ABORT,'test failure'); END;").unwrap();
    assert_eq!(
        s.replace_device("qa-company-a", &old_grant.device_id, at + 3600, at + 1),
        Err("database_error")
    );
    assert_eq!(s.customer_devices("qa-company-a").unwrap(), before_a);
    assert_eq!(s.customer_devices("qa-company-b").unwrap(), before_b);
    probe.execute_batch("DROP TRIGGER reject_new_key").unwrap();
    drop(probe);
    let replacement = s
        .replace_device("qa-company-a", &old_grant.device_id, at + 3600, at + 1)
        .unwrap();
    assert_eq!(s.customers().unwrap()[0].active_devices, 0);
    assert!(!s.customer_devices("qa-company-a").unwrap()[0].active);
    assert_eq!(s.customer_devices("qa-company-b").unwrap(), before_b);
    assert_eq!(
        s.replace_device("qa-company-a", &old_grant.device_id, at + 3600, at + 2),
        Err("device_not_found_or_inactive")
    );
    let denied = a.prove(&mut s, Operation::Renew, None, at + 2).unwrap();
    assert_eq!(grant(&s, &denied).denial.as_deref(), Some("device_revoked"));
    // A previously signed offline grant is never extended or rewritten.
    assert_eq!(grant(&s, &old).valid_until, old_grant.valid_until);
    let new = Device::new();
    let renewed = new
        .prove(&mut s, Operation::Register, Some(&replacement), at + 3)
        .unwrap();
    assert_eq!(grant(&s, &renewed).customer_id, "qa-company-a");
    assert_eq!(s.customers().unwrap()[0].active_devices, 1);
    let next = Device::new();
    assert_eq!(
        next.prove(&mut s, Operation::Register, Some(&replacement), at + 4)
            .unwrap_err(),
        "registration_key_used"
    );
    drop(s);
    let reopened = Store::open(&f.0).unwrap();
    assert_eq!(reopened.customers().unwrap()[0].active_devices, 1);
    assert_eq!(reopened.customer_devices("qa-company-b").unwrap(), before_b);
}

#[test]
fn local_operator_cli_lists_and_replaces_only_the_selected_customer_device() {
    let fixture = Fixture::new();
    let mut store = Store::init(&fixture.0).unwrap();
    let at = now().unwrap();
    setup(&mut store, "qa-cli-a", 1, at);
    setup(&mut store, "qa-cli-b", 1, at);
    let old = Device::new();
    let token = store.issue_key("qa-cli-a", at + 3600, at).unwrap();
    let signed = old
        .prove(&mut store, Operation::Register, Some(&token), at)
        .unwrap();
    let device = grant(&store, &signed).device_id;
    drop(store);
    let cli = |args: &[&str]| {
        std::process::Command::new(env!("CARGO_BIN_EXE_asterism-license-server"))
            .arg(&fixture.0)
            .args(args)
            .output()
            .unwrap()
    };
    let list = cli(&["list-customers"]);
    assert!(list.status.success());
    let customers: serde_json::Value = serde_json::from_slice(&list.stdout).unwrap();
    assert_eq!(customers[0]["customer_id"], "qa-cli-a");
    assert_eq!(customers[0]["active_devices"], 1);
    let listed = cli(&["list-devices", "qa-cli-a"]);
    assert!(listed.status.success());
    let devices: serde_json::Value = serde_json::from_slice(&listed.stdout).unwrap();
    assert_eq!(devices[0]["device_id"], device.as_str());
    assert!(devices[0].get("public_key").is_none());
    let until = (at + 3600).to_string();
    let issued = cli(&["issue-customer-admin", "qa-cli-a", &until]);
    assert!(issued.status.success());
    let admin = std::str::from_utf8(&issued.stdout).unwrap().trim();
    let mut check = Store::open(&fixture.0).unwrap();
    assert_eq!(
        check.admin_devices(admin, now().unwrap()).unwrap()[0].device_id,
        device
    );
    drop(check);
    let revoked = cli(&["revoke-customer-admin", "qa-cli-a"]);
    assert!(revoked.status.success());
    let mut check = Store::open(&fixture.0).unwrap();
    assert_eq!(
        check.admin_devices(admin, now().unwrap()),
        Err("invalid_admin_credential")
    );
    drop(check);
    let denied = cli(&["replace-device", "qa-cli-b", &device, &until]);
    assert!(!denied.status.success());
    assert!(denied.stdout.is_empty());
    let replaced = cli(&["replace-device", "qa-cli-a", &device, &until]);
    assert!(replaced.status.success());
    let key = std::str::from_utf8(&replaced.stdout).unwrap().trim();
    assert!(token_digest(key).is_ok());
    let mut reopened = Store::open(&fixture.0).unwrap();
    assert!(!reopened.customer_devices("qa-cli-a").unwrap()[0].active);
    assert!(reopened.customer_devices("qa-cli-b").unwrap().is_empty());
    let at = now().unwrap();
    let new = Device::new();
    let signed = new
        .prove(&mut reopened, Operation::Register, Some(key), at)
        .unwrap();
    assert_eq!(grant(&reopened, &signed).customer_id, "qa-cli-a");
    assert_eq!(reopened.customers().unwrap()[0].active_devices, 1);
}

#[test]
fn customer_admin_scoped_credential_atomic_replacement_retry_and_reserved_slot() {
    let f = Fixture::new();
    let mut s = Store::init(&f.0).unwrap();
    let at = 1_800_000_000;
    setup(&mut s, "qa-admin-a", 1, at);
    setup(&mut s, "qa-admin-b", 1, at);
    let a = Device::new();
    let b = Device::new();
    let t = s.issue_key("qa-admin-a", at + 3600, at).unwrap();
    let old = a.prove(&mut s, Operation::Register, Some(&t), at).unwrap();
    let g = grant(&s, &old);
    let t = s.issue_key("qa-admin-b", at + 3600, at).unwrap();
    let b_signed = b.prove(&mut s, Operation::Register, Some(&t), at).unwrap();
    let other = grant(&s, &b_signed);
    let generic = s.issue_key("qa-admin-a", at + 3600, at).unwrap();
    let admin = s.issue_customer_admin("qa-admin-a", at + 3600, at).unwrap();
    let admin_b = s.issue_customer_admin("qa-admin-b", at + 3600, at).unwrap();
    let token = random_token().unwrap();
    let digest = token_digest(&token).unwrap();
    assert_eq!(
        s.admin_devices(&admin, at).unwrap()[0].device_id,
        g.device_id
    );
    assert_eq!(
        s.admin_devices(&admin_b, at).unwrap()[0].device_id,
        other.device_id
    );
    assert_eq!(
        s.admin_devices(&generic, at),
        Err("invalid_admin_credential")
    );
    assert_eq!(
        s.admin_replace_device(&admin, &other.device_id, &digest, at),
        Err("device_not_found_or_inactive")
    );
    assert!(s.admin_devices(&admin_b, at).unwrap()[0].active);
    // Failed key insertion leaves the old PC active and no reservation.
    let probe = rusqlite::Connection::open(f.0.join("license.sqlite")).unwrap();
    probe.execute_batch("CREATE TRIGGER reject_admin_key BEFORE INSERT ON registration_keys BEGIN SELECT RAISE(ABORT,'test failure'); END;").unwrap();
    assert_eq!(
        s.admin_replace_device(&admin, &g.device_id, &digest, at),
        Err("database_error")
    );
    assert!(s.admin_devices(&admin, at).unwrap()[0].active);
    probe
        .execute_batch("DROP TRIGGER reject_admin_key")
        .unwrap();
    let stored: String = probe
        .query_row(
            "SELECT digest FROM customer_admins WHERE customer='qa-admin-a'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(stored, token_digest(&admin).unwrap());
    assert_ne!(stored, admin);
    drop(probe);
    // Simultaneous first calls, same retained token digest, same expiry and exactly one revoke.
    drop(s);
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
    let run = || {
        let path = f.0.clone();
        let barrier = barrier.clone();
        let admin = admin.clone();
        let device = g.device_id.clone();
        let digest = digest.clone();
        std::thread::spawn(move || {
            let mut s = Store::open(&path).unwrap();
            barrier.wait();
            s.admin_replace_device(&admin, &device, &digest, at + 1)
                .unwrap()
        })
    };
    let first = run();
    let second = run();
    let response = first.join().unwrap();
    assert_eq!(response, second.join().unwrap());
    let mut s = Store::open(&f.0).unwrap();
    assert_eq!(
        s.admin_replace_device(&admin, &g.device_id, &digest, at + 2)
            .unwrap(),
        response
    );
    let alternate = token_digest(&random_token().unwrap()).unwrap();
    assert_eq!(
        s.admin_replace_device(&admin, &g.device_id, &alternate, at + 2),
        Err("replacement_already_requested")
    );
    let inventory = s.admin_devices(&admin, at + 2).unwrap();
    assert!(!inventory[0].active);
    assert_eq!(inventory[0].state, AdminDeviceState::ReplacementPending);
    assert_eq!(inventory[0].pending_until, Some(response.expires_at));
    assert_eq!(grant(&s, &old).valid_until, g.valid_until);
    let denied = a.prove(&mut s, Operation::Renew, None, at + 2).unwrap();
    assert_eq!(grant(&s, &denied).denial.as_deref(), Some("device_revoked"));
    let new = Device::new();
    assert_eq!(
        new.prove(&mut s, Operation::Register, Some(&generic), at + 2)
            .unwrap_err(),
        "pc_limit"
    );
    let signed = new
        .prove(&mut s, Operation::Register, Some(&token), at + 3)
        .unwrap();
    assert_eq!(grant(&s, &signed).customer_id, "qa-admin-a");
    let inventory = s.admin_devices(&admin, at + 3).unwrap();
    let retired = inventory.iter().find(|d| d.device_id == g.device_id).unwrap();
    assert_eq!(retired.state, AdminDeviceState::ReplacementConsumed);
    assert_eq!(retired.pending_until, None);
    let duplicate = Device::new();
    assert_eq!(
        duplicate
            .prove(&mut s, Operation::Register, Some(&token), at + 4)
            .unwrap_err(),
        "registration_key_used"
    );
    assert!(s.admin_devices(&admin_b, at + 4).unwrap()[0].active);
    let replacement_token = random_token().unwrap();
    let replacement_digest = token_digest(&replacement_token).unwrap();
    let device = grant(&s, &signed).device_id;
    let response2 = s
        .admin_replace_device(&admin, &device, &replacement_digest, at + 5)
        .unwrap();
    assert!(response2.expires_at > at + 5);
    let rotated = s
        .issue_customer_admin("qa-admin-a", at + 200, at + 6)
        .unwrap();
    assert_eq!(
        s.admin_devices(&admin, at + 6),
        Err("invalid_admin_credential")
    );
    let inventory = s.admin_devices(&rotated, at + 6).unwrap();
    let recoverable = inventory.iter().find(|d| d.device_id == device).unwrap();
    assert_eq!(recoverable.state, AdminDeviceState::ReplacementRecoverable);
    assert_eq!(recoverable.pending_until, None);
    assert_eq!(
        s.admin_replace_device(&rotated, &device, &replacement_digest, at + 6),
        Err("replacement_already_requested")
    );
    // Rotation has invalidated the unconsumed previous key; a new admin
    // can recover the same vacated slot without taking another PC.
    let recovered_token = random_token().unwrap();
    let recovered_digest = token_digest(&recovered_token).unwrap();
    let recovered = s
        .admin_replace_device(&rotated, &device, &recovered_digest, at + 7)
        .unwrap();
    assert_eq!(recovered.expires_at, at + 200);
    let d = Device::new();
    assert_eq!(
        d.prove(
            &mut s,
            Operation::Register,
            Some(&replacement_token),
            at + 7
        )
        .unwrap_err(),
        "invalid_registration_key"
    );
    assert!(d
        .prove(&mut s, Operation::Register, Some(&recovered_token), at + 8)
        .is_ok());
    assert_eq!(
        s.admin_replace_device(&rotated, &device, &alternate, at + 9),
        Err("replacement_already_requested")
    );
    assert_eq!(
        s.admin_devices(&rotated, at + 200),
        Err("invalid_admin_credential")
    );
    s.revoke_customer_admin("qa-admin-a", at + 201).unwrap();
    assert_eq!(
        s.admin_devices(&rotated, at + 201),
        Err("invalid_admin_credential")
    );
    assert!(s.admin_devices(&admin_b, at + 201).is_ok());
    // Lost client token: natural expiry (not admin rotation) reopens only the
    // original unused reservation. Inventory exposes no key or digest.
    let lost = random_token().unwrap();
    let lost_digest = token_digest(&lost).unwrap();
    let pending = s.admin_replace_device(&admin_b, &other.device_id, &lost_digest, at + 202).unwrap();
    assert_eq!(s.admin_devices(&admin_b, pending.expires_at - 1).unwrap()[0].state,
        AdminDeviceState::ReplacementPending);
    let row = &s.admin_devices(&admin_b, pending.expires_at).unwrap()[0];
    assert_eq!(row.state, AdminDeviceState::ReplacementRecoverable);
    assert_eq!(row.pending_until, None);
    let fresh = random_token().unwrap();
    s.admin_replace_device(&admin_b, &other.device_id, &token_digest(&fresh).unwrap(), pending.expires_at).unwrap();
    let target = Device::new();
    assert_eq!(target.prove(&mut s, Operation::Register, Some(&lost), pending.expires_at).unwrap_err(), "invalid_registration_key");
    assert!(target.prove(&mut s, Operation::Register, Some(&fresh), pending.expires_at).is_ok());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn customer_admin_loopback_http_requires_scoped_credential_and_no_developer_route() {
    let f = Fixture::new();
    let mut s = Store::init(&f.0).unwrap();
    let at = now().unwrap();
    setup(&mut s, "qa-http-admin-a", 1, at);
    setup(&mut s, "qa-http-admin-b", 1, at);
    let a = Device::new();
    let b = Device::new();
    let t = s.issue_key("qa-http-admin-a", at + 3600, at).unwrap();
    let signed = a.prove(&mut s, Operation::Register, Some(&t), at).unwrap();
    let device = grant(&s, &signed).device_id;
    let t = s.issue_key("qa-http-admin-b", at + 3600, at).unwrap();
    let signed = b.prove(&mut s, Operation::Register, Some(&t), at).unwrap();
    let other = grant(&s, &signed).device_id;
    let admin = s
        .issue_customer_admin("qa-http-admin-a", at + 3600, at)
        .unwrap();
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();
    let worker = tokio::spawn(async move { axum::serve(listener, router(s)).await.unwrap() });
    tokio::task::spawn_blocking(move|| {
        let empty=serde_json::json!({});
        assert_eq!(post(addr,"/v1/customer-admin/devices",&empty).0,401);
        let bogus=random_token().unwrap();
        assert_eq!(post_auth(addr,"/v1/customer-admin/devices",&empty,Some(&bogus)).0,401);
        let (status,body)=post_auth(addr,"/v1/customer-admin/devices",&empty,Some(&admin));
        assert_eq!(status,200);
        let items: serde_json::Value=serde_json::from_str(&body).unwrap();
        assert_eq!(items.as_array().unwrap().len(),1);
        assert_eq!(items[0]["device_id"],device.as_str());
        assert_eq!(items[0]["state"],"active");
        assert!(items[0]["pending_until"].is_null());
        assert!(!body.contains(&other));
        assert!(!body.contains(&admin));
        let token=random_token().unwrap();
        let digest=token_digest(&token).unwrap();
        let wrong=AdminReplaceRequest{device_id:other,registration_digest:digest.clone()};
        assert_eq!(post_auth(addr,"/v1/customer-admin/replace",&wrong,Some(&admin)).0,401);
        let forged=serde_json::json!({"device_id":device,"registration_digest":digest,"customer":"qa-http-admin-b"});
        assert_eq!(post_auth(addr,"/v1/customer-admin/replace",&forged,Some(&admin)).0,422);
        let req=AdminReplaceRequest{device_id:device,registration_digest:digest};
        let (status,body)=post_auth(addr,"/v1/customer-admin/replace",&req,Some(&admin));
        assert_eq!(status,200,"{body}");
        let result: AdminReplacement=serde_json::from_str(&body).unwrap();
        let (status,body)=post_auth(addr,"/v1/customer-admin/devices",&empty,Some(&admin));
        assert_eq!(status,200);
        let rows: Vec<AdminDeviceSummary>=serde_json::from_str(&body).unwrap();
        assert_eq!(rows[0].state,AdminDeviceState::ReplacementPending);
        assert_eq!(rows[0].pending_until,Some(result.expires_at));
        assert!(!body.contains(&token));
        assert!(!body.contains(&req.registration_digest));
        let (status,body)=post_auth(addr,"/v1/customer-admin/replace",&req,Some(&admin));
        assert_eq!(status,200);
        assert_eq!(serde_json::from_str::<AdminReplacement>(&body).unwrap(),result);
        let d=Device::new();
        let (status,body)=post(addr,"/v1/challenge",&d.challenge_request(Operation::Register));
        assert_eq!(status,200);
        let challenge=serde_json::from_str(&body).unwrap();
        let request=d.request(Operation::Register,&challenge,Some(&token));
        assert_eq!(post(addr,"/v1/prove",&request).0,200);
        assert_eq!(post_auth(addr,"/v1/admin/set-customer",&empty,Some(&admin)).0,404);
    }).await.unwrap();
    worker.abort();
    let _ = worker.await;
}

#[test]
fn previous_authority_schema_migrates_without_changing_existing_license() {
    let f = Fixture::new();
    let mut s = Store::init(&f.0).unwrap();
    let at = 1_800_000_000;
    setup(&mut s, "qa-old", 1, at);
    let d = Device::new();
    let t = s.issue_key("qa-old", at + 1000, at).unwrap();
    let signed = d.prove(&mut s, Operation::Register, Some(&t), at).unwrap();
    let g = grant(&s, &signed);
    let public = s.public_key();
    drop(s);
    let c = rusqlite::Connection::open(f.0.join("license.sqlite")).unwrap();
    c.execute_batch("DROP TABLE admin_replacements; DROP TABLE customer_admins;")
        .unwrap();
    drop(c);
    let mut s = Store::open(&f.0).unwrap();
    assert_eq!(s.public_key(), public);
    let renewed = d.prove(&mut s, Operation::Renew, None, at + 1).unwrap();
    assert_eq!(grant(&s, &renewed).device_id, g.device_id);
    let admin = s.issue_customer_admin("qa-old", at + 1000, at + 1).unwrap();
    assert_eq!(
        s.admin_devices(&admin, at + 1).unwrap()[0].device_id,
        g.device_id
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn host_cutover_preserves_pending_replacement_and_existing_devices() {
    let old = Fixture::new();
    let new = Fixture::new();
    let mut store = Store::init(&old.0).unwrap();
    let at = now().unwrap();
    setup(&mut store, "qa-cutover-a", 1, at);
    setup(&mut store, "qa-cutover-b", 1, at);
    let a_key = store.issue_key("qa-cutover-a", at + 3600, at).unwrap();
    let b_key = store.issue_key("qa-cutover-b", at + 3600, at).unwrap();
    let admin = store.issue_customer_admin("qa-cutover-a", at + 3600, at).unwrap();
    let public = decode_exact(&store.public_key(), 32).unwrap();
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let old_addr = listener.local_addr().unwrap();
    // Reserve a different endpoint while both sockets exist; only the old
    // authority serves requests before cutover.
    let new_listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let new_addr = new_listener.local_addr().unwrap();
    assert_ne!(old_addr, new_addr);
    let worker = tokio::spawn(async move { axum::serve(listener, router(store)).await.unwrap() });
    fn exchange(addr: SocketAddr, d: &Device, op: Operation, token: Option<&str>) -> (u16, String) {
        let (status, body) = post(addr, "/v1/challenge", &d.challenge_request(op));
        assert_eq!(status, 200);
        let challenge: ChallengeResponse = serde_json::from_str(&body).unwrap();
        post(addr, "/v1/prove", &d.request(op, &challenge, token))
    }
    let before_public = public.clone();
    let (a, b, a_id, b_id, before, token, receipt, request, admin) =
        tokio::task::spawn_blocking(move || {
            let a = Device::new();
            let b = Device::new();
            let (status, body) = exchange(old_addr, &a, Operation::Register, Some(&a_key));
            assert_eq!(status, 200);
            let before: SignedGrant = serde_json::from_str(&body).unwrap();
            let g = verify_signed_grant(&before_public, &before).unwrap();
            let (status, body) = exchange(old_addr, &b, Operation::Register, Some(&b_key));
            assert_eq!(status, 200);
            let b_grant: SignedGrant = serde_json::from_str(&body).unwrap();
            let b_id = verify_signed_grant(&before_public, &b_grant).unwrap().device_id;
            let token = random_token().unwrap();
            let request = AdminReplaceRequest {
                device_id: g.device_id.clone(),
                registration_digest: token_digest(&token).unwrap(),
            };
            let (status, body) = post_auth(old_addr, "/v1/customer-admin/replace", &request, Some(&admin));
            assert_eq!(status, 200);
            let receipt: AdminReplacement = serde_json::from_str(&body).unwrap();
            (a, b, g.device_id, b_id, before, token, receipt, request, admin)
        }).await.unwrap();
    // Shut down the source before the final snapshot. Never serve the
    // source and restored copy concurrently.
    worker.abort();
    let _ = worker.await;
    assert!(TcpStream::connect_timeout(&old_addr, Duration::from_secs(2)).is_err());
    let source = Store::open(&old.0).unwrap();
    source.backup(&new.0).unwrap();
    drop(source);
    let restored = Store::open(&new.0).unwrap();
    assert_eq!(decode_exact(&restored.public_key(), 32).unwrap(), public);
    assert_eq!(verify_signed_grant(&public, &before).unwrap().device_id, a_id);
    let migrated = tokio::spawn(async move { axum::serve(new_listener, router(restored)).await.unwrap() });
    tokio::task::spawn_blocking(move || {
        let empty = serde_json::json!({});
        let (status, body) = post_auth(new_addr, "/v1/customer-admin/devices", &empty, Some(&admin));
        assert_eq!(status, 200);
        let rows: Vec<AdminDeviceSummary> = serde_json::from_str(&body).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].device_id, a_id);
        assert_eq!(rows[0].state, AdminDeviceState::ReplacementPending);
        assert_eq!(rows[0].pending_until, Some(receipt.expires_at));
        assert!(!body.contains(&b_id));
        let (status, body) = post_auth(new_addr, "/v1/customer-admin/replace", &request, Some(&admin));
        assert_eq!(status, 200);
        assert_eq!(serde_json::from_str::<AdminReplacement>(&body).unwrap(), receipt);
        let (status, body) = exchange(new_addr, &a, Operation::Renew, None);
        assert_eq!(status, 200);
        let denied: SignedGrant = serde_json::from_str(&body).unwrap();
        let denied = verify_signed_grant(&public, &denied).unwrap();
        assert_eq!(denied.device_id, a_id);
        assert!(denied.denial.is_some());
        let (status, body) = exchange(new_addr, &b, Operation::Renew, None);
        assert_eq!(status, 200);
        let renewed: SignedGrant = serde_json::from_str(&body).unwrap();
        let renewed = verify_signed_grant(&public, &renewed).unwrap();
        assert_eq!(renewed.device_id, b_id);
        assert!(renewed.denial.is_none());
        let replacement = Device::new();
        let (status, body) = exchange(new_addr, &replacement, Operation::Register, Some(&token));
        assert_eq!(status, 200);
        let registered: SignedGrant = serde_json::from_str(&body).unwrap();
        let g = verify_signed_grant(&public, &registered).unwrap();
        assert_eq!(g.customer_id, "qa-cutover-a");
        assert_ne!(g.device_id, a_id);
        assert!(g.denial.is_none());
        assert_eq!(exchange(new_addr, &Device::new(), Operation::Register, Some(&token)).0, 401);
        let (status, body) = post_auth(new_addr, "/v1/customer-admin/devices", &empty, Some(&admin));
        assert_eq!(status, 200);
        let rows: Vec<AdminDeviceSummary> = serde_json::from_str(&body).unwrap();
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().any(|r| r.device_id == a_id && r.state == AdminDeviceState::ReplacementConsumed));
        assert!(rows.iter().any(|r| r.device_id == g.device_id && r.state == AdminDeviceState::Active));
    }).await.unwrap();
    migrated.abort();
    let _ = migrated.await;
}
