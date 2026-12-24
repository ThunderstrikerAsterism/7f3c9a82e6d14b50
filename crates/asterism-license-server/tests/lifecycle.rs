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
    let body = serde_json::to_string(body).unwrap();
    let mut c = TcpStream::connect_timeout(&addr, Duration::from_secs(5)).unwrap();
    c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    write!(c,"POST {path} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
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
