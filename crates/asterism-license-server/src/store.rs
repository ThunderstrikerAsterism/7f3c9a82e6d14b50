//! SQLite authority for customer, device, token and module state.
use crate::{private_storage, protocol::*};
use ring::{
    rand::SystemRandom,
    signature::{Ed25519KeyPair, KeyPair, UnparsedPublicKey, ED25519},
};
use rusqlite::{
    params, Connection, OpenFlags, OptionalExtension, Transaction, TransactionBehavior,
};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use zeroize::Zeroizing;

type Result<T> = std::result::Result<T, &'static str>;
const DB: &str = "license.sqlite";
const KEY: &str = "signing-key.pk8";
const SCHEMA: &str = "
PRAGMA foreign_keys=ON;
CREATE TABLE meta(id INTEGER PRIMARY KEY CHECK(id=1), version INTEGER NOT NULL, key_id TEXT NOT NULL, last_time INTEGER NOT NULL);
CREATE TABLE customers(id TEXT PRIMARY KEY, active INTEGER NOT NULL CHECK(active IN (0,1)), pc_limit INTEGER NOT NULL CHECK(pc_limit BETWEEN 1 AND 10000));
CREATE TABLE entitlements(customer TEXT NOT NULL REFERENCES customers(id), module TEXT NOT NULL, source TEXT NOT NULL, valid_until INTEGER NOT NULL, active INTEGER NOT NULL CHECK(active IN (0,1)), PRIMARY KEY(customer,module,source));
CREATE TABLE devices(id TEXT PRIMARY KEY, customer TEXT NOT NULL REFERENCES customers(id), public_key TEXT UNIQUE NOT NULL, active INTEGER NOT NULL CHECK(active IN (0,1)), created_at INTEGER NOT NULL);
CREATE INDEX device_slots ON devices(customer,active);
CREATE TABLE registration_keys(digest TEXT PRIMARY KEY, customer TEXT NOT NULL REFERENCES customers(id), expires_at INTEGER NOT NULL, consumed_device TEXT REFERENCES devices(id));
CREATE TABLE challenges(nonce TEXT PRIMARY KEY, public_key TEXT NOT NULL, operation TEXT NOT NULL, expires_at INTEGER NOT NULL);
CREATE INDEX challenge_key ON challenges(public_key);
CREATE TABLE events(id INTEGER PRIMARY KEY, at INTEGER NOT NULL, customer TEXT NOT NULL REFERENCES customers(id), device TEXT, action TEXT NOT NULL);
";
fn sql<T>(r: rusqlite::Result<T>) -> Result<T> {
    r.map_err(|_| "database_error")
}
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 96
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b))
}
fn storage<T>(r: std::result::Result<T, String>) -> Result<T> {
    r.map_err(|_| "private_storage_error")
}
fn io<T>(r: std::io::Result<T>) -> Result<T> {
    r.map_err(|_| "storage_io_error")
}
pub fn now() -> Result<i64> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| "invalid_clock")?
        .as_secs()
        .try_into()
        .map_err(|_| "invalid_clock")?)
}
fn write_new(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut file = io(fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path))?;
    storage(private_storage::protect_file(path))?;
    io(file.write_all(bytes))?;
    io(file.sync_all())
}
fn db_open(path: &Path, create: bool) -> Result<Connection> {
    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE
        | if create {
            OpenFlags::SQLITE_OPEN_CREATE
        } else {
            OpenFlags::empty()
        };
    let conn = sql(Connection::open_with_flags(path, flags))?;
    sql(conn.busy_timeout(Duration::from_secs(5)))?;
    sql(conn.execute_batch("PRAGMA foreign_keys=ON;"))?;
    Ok(conn)
}
fn protect_root(path: &Path) -> Result<PathBuf> {
    let parent = io(path
        .parent()
        .ok_or("absolute_data_path_required")?
        .canonicalize())?;
    let intended = parent.join(path.file_name().ok_or("absolute_data_path_required")?);
    if intended.ancestors().any(|p| p.join(".git").exists()) {
        return Err("repository_data_path_forbidden");
    }
    storage(private_storage::private_directory(path))
}
/// Operator-only overview. No signing material, registration digests or
/// public device keys are exposed by these summaries.
#[derive(Debug, serde::Serialize, PartialEq, Eq)]
pub struct CustomerSummary {
    pub customer_id: String,
    pub active: bool,
    pub pc_limit: u32,
    pub active_devices: u32,
    pub base_valid_until: Option<i64>,
}

#[derive(Debug, serde::Serialize, PartialEq, Eq)]
pub struct DeviceSummary {
    pub device_id: String,
    pub active: bool,
    pub created_at: i64,
}

pub struct Store {
    conn: Connection,
    key: Ed25519KeyPair,
    root: PathBuf,
}
impl Store {
    /// Explicit new installation only. Never replace keys or open an ERP DB.
    pub fn init(path: &Path) -> Result<Self> {
        if path.exists() && io(fs::read_dir(path))?.next().is_some() {
            return Err("directory_not_empty");
        }
        let root = protect_root(path)?;
        if root.join(DB).exists() || root.join(KEY).exists() {
            return Err("already_initialized");
        }
        let pkcs8 =
            Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).map_err(|_| "key_generation")?;
        let key = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).map_err(|_| "invalid_signing_key")?;
        write_new(&root.join(KEY), pkcs8.as_ref())?;
        let conn = db_open(&root.join(DB), true)?;
        sql(conn.execute_batch(SCHEMA))?;
        sql(conn.execute(
            "INSERT INTO meta VALUES(1,?1,?2,0)",
            params![VERSION, key_id(&key)],
        ))?;
        storage(private_storage::protect_sqlite_files(&root.join(DB)))?;
        Ok(Self { conn, key, root })
    }
    pub fn open(path: &Path) -> Result<Self> {
        if !path.is_dir() || !path.join(DB).is_file() || !path.join(KEY).is_file() {
            return Err("not_initialized");
        }
        let root = protect_root(path)?;
        storage(private_storage::protect_file(&root.join(KEY)))?;
        storage(private_storage::protect_sqlite_files(&root.join(DB)))?;
        let bytes = Zeroizing::new(io(fs::read(root.join(KEY)))?);
        let key = Ed25519KeyPair::from_pkcs8(&bytes).map_err(|_| "invalid_signing_key")?;
        let conn = db_open(&root.join(DB), false)?;
        let (version, id): (u32, String) = sql(conn.query_row(
            "SELECT version,key_id FROM meta WHERE id=1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        ))?;
        if version != VERSION || id != key_id(&key) {
            return Err("database_key_mismatch");
        }
        Ok(Self { conn, key, root })
    }
    pub fn public_key(&self) -> String {
        encode(self.key.public_key().as_ref())
    }
    pub fn create_customer(&mut self, id: &str, pc_limit: u32) -> Result<()> {
        if !valid_id(id) || !(1..=10000).contains(&pc_limit) {
            return Err("invalid_customer");
        }
        sql(self.conn.execute(
            "INSERT INTO customers VALUES(?1,1,?2)",
            params![id, pc_limit],
        ))?;
        Ok(())
    }
    pub fn set_customer(&mut self, id: &str, active: bool, pc_limit: u32) -> Result<()> {
        if !(1..=10000).contains(&pc_limit) {
            return Err("invalid_pc_limit");
        }
        let tx = sql(self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate))?;
        let slots: u32 = sql(tx.query_row(
            "SELECT count(*) FROM devices WHERE customer=?1 AND active=1",
            [id],
            |r| r.get(0),
        ))?;
        if slots > pc_limit {
            return Err("pc_limit_below_active_count");
        }
        if sql(tx.execute(
            "UPDATE customers SET active=?2,pc_limit=?3 WHERE id=?1",
            params![id, active, pc_limit],
        ))? != 1
        {
            return Err("customer_not_found");
        }
        sql(tx.commit())
    }
    pub fn set_entitlement(
        &mut self,
        customer: &str,
        module: &str,
        source: &str,
        valid_until: i64,
        active: bool,
    ) -> Result<()> {
        if !valid_id(customer) || !valid_id(module) || !valid_id(source) || valid_until <= 0 {
            return Err("invalid_entitlement");
        }
        sql(self.conn.execute("INSERT INTO entitlements VALUES(?1,?2,?3,?4,?5) ON CONFLICT(customer,module,source) DO UPDATE SET valid_until=excluded.valid_until,active=excluded.active",params![customer,module,source,valid_until,active]))?;
        Ok(())
    }
    pub fn issue_key(&mut self, customer: &str, expires_at: i64, at: i64) -> Result<String> {
        if expires_at <= at {
            return Err("invalid_expiry");
        }
        let active: bool = sql(self.conn.query_row(
            "SELECT active FROM customers WHERE id=?1",
            [customer],
            |r| r.get(0),
        ))
        .map_err(|_| "customer_not_found")?;
        if !active {
            return Err("customer_inactive");
        }
        let token = random_token()?;
        sql(self.conn.execute(
            "INSERT INTO registration_keys VALUES(?1,?2,?3,NULL)",
            params![token_digest(&token)?, customer, expires_at],
        ))?;
        Ok(token)
    }
    pub fn revoke_device(&mut self, customer: &str, device: &str, at: i64) -> Result<()> {
        let tx = sql(self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate))?;
        if sql(tx.execute(
            "UPDATE devices SET active=0 WHERE customer=?1 AND id=?2 AND active=1",
            params![customer, device],
        ))? != 1
        {
            return Err("device_not_found_or_inactive");
        }
        sql(tx.execute(
            "INSERT INTO events(at,customer,device,action) VALUES(?1,?2,?3,'revoke')",
            params![at, customer, device],
        ))?;
        sql(tx.commit())
    }
    /// Local operator inventory, including suspended customers.
    pub fn customers(&self) -> Result<Vec<CustomerSummary>> {
        let mut stmt = sql(self.conn.prepare(
            "SELECT c.id,c.active,c.pc_limit,
              (SELECT count(*) FROM devices d WHERE d.customer=c.id AND d.active=1),
              (SELECT max(valid_until) FROM entitlements e WHERE e.customer=c.id AND e.module='base' AND e.active=1)
             FROM customers c ORDER BY c.id",
        ))?;
        let rows = sql(stmt.query_map([], |r| {
            Ok(CustomerSummary {
                customer_id: r.get(0)?,
                active: r.get(1)?,
                pc_limit: r.get(2)?,
                active_devices: r.get(3)?,
                base_valid_until: r.get(4)?,
            })
        }))?;
        sql(rows.collect())
    }

    /// Local operator inventory for one explicit customer.
    pub fn customer_devices(&self, customer: &str) -> Result<Vec<DeviceSummary>> {
        if !sql(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM customers WHERE id=?1)",
            [customer],
            |r| r.get::<_, bool>(0),
        ))? {
            return Err("customer_not_found");
        }
        let mut stmt = sql(self.conn.prepare(
            "SELECT id,active,created_at FROM devices WHERE customer=?1 ORDER BY created_at,id",
        ))?;
        let rows = sql(stmt.query_map([customer], |r| {
            Ok(DeviceSummary {
                device_id: r.get(0)?,
                active: r.get(1)?,
                created_at: r.get(2)?,
            })
        }))?;
        sql(rows.collect())
    }

    /// Local operator replacement. Revocation and new one-use key issuance
    /// are one immediate transaction; no key is returned before commit.
    /// This is NOT an HTTP/customer-admin authorization endpoint.
    pub fn replace_device(
        &mut self,
        customer: &str,
        device: &str,
        expires_at: i64,
        at: i64,
    ) -> Result<String> {
        if expires_at <= at {
            return Err("invalid_expiry");
        }
        let tx = sql(self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate))?;
        check_clock(&tx, at)?;
        let active: bool = sql(tx
            .query_row(
                "SELECT active FROM customers WHERE id=?1",
                [customer],
                |r| r.get(0),
            )
            .optional())?
        .ok_or("customer_not_found")?;
        if !active {
            return Err("customer_inactive");
        }
        if enabled_base(&tx, customer, at)?.is_none() {
            return Err("base_inactive");
        }
        let token = random_token()?;
        if sql(tx.execute(
            "UPDATE devices SET active=0 WHERE customer=?1 AND id=?2 AND active=1",
            params![customer, device],
        ))? != 1
        {
            return Err("device_not_found_or_inactive");
        }
        sql(tx.execute(
            "INSERT INTO registration_keys VALUES(?1,?2,?3,NULL)",
            params![token_digest(&token)?, customer, expires_at],
        ))?;
        sql(tx.execute(
            "INSERT INTO events(at,customer,device,action) VALUES(?1,?2,?3,'replace')",
            params![at, customer, device],
        ))?;
        sql(tx.commit())?;
        Ok(token)
    }
    /// Snapshot authority DB and same signing key into a new protected
    /// directory. A restore is opening that complete, key-matched snapshot.
    /// Transfer/retirement of the old live host remains LIC-06.
    pub fn backup(&self, path: &Path) -> Result<()> {
        if path.exists() && io(fs::read_dir(path))?.next().is_some() {
            return Err("backup_target_exists");
        }
        let root = protect_root(path)?;
        if root == self.root || root.join(DB).exists() || root.join(KEY).exists() {
            return Err("backup_target_exists");
        }
        let bytes = Zeroizing::new(io(fs::read(self.root.join(KEY)))?);
        write_new(&root.join(KEY), &bytes)?;
        let mut target = db_open(&root.join(DB), true)?;
        {
            let backup = sql(rusqlite::backup::Backup::new(&self.conn, &mut target))?;
            sql(backup.run_to_completion(128, Duration::from_millis(10), None))?;
        }
        let check: String = sql(target.query_row("PRAGMA quick_check", [], |r| r.get(0)))?;
        if check != "ok" {
            return Err("backup_integrity");
        }
        drop(target);
        storage(private_storage::protect_sqlite_files(&root.join(DB)))?;
        Self::open(&root).map(|_| ())
    }
    pub fn challenge(&mut self, request: ChallengeRequest, at: i64) -> Result<ChallengeResponse> {
        decode_exact(&request.public_key, 32)?;
        let until = at.checked_add(CHALLENGE_SECONDS).ok_or("invalid_clock")?;
        let tx = sql(self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate))?;
        check_clock(&tx, at)?;
        sql(tx.execute("DELETE FROM challenges WHERE expires_at<=?1", [at]))?;
        let total: u32 = sql(tx.query_row("SELECT count(*) FROM challenges", [], |r| r.get(0)))?;
        let key_count: u32 = sql(tx.query_row(
            "SELECT count(*) FROM challenges WHERE public_key=?1",
            [&request.public_key],
            |r| r.get(0),
        ))?;
        if total >= 4096 || key_count >= 10 {
            return Err("challenge_limit");
        }
        let nonce = random_token()?;
        sql(tx.execute(
            "INSERT INTO challenges VALUES(?1,?2,?3,?4)",
            params![nonce, request.public_key, request.operation.label(), until],
        ))?;
        sql(tx.commit())?;
        Ok(ChallengeResponse {
            nonce,
            expires_at: until,
        })
    }
    pub fn prove(&mut self, request: ProofRequest, at: i64) -> Result<SignedGrant> {
        let pubkey = decode_exact(&request.public_key, 32)?;
        decode_exact(&request.nonce, 32)?;
        let signature = decode_exact(&request.signature, 64)?;
        let digest = match (request.operation, request.registration_key.as_deref()) {
            (Operation::Register, Some(v)) => token_digest(v)?,
            (Operation::Renew, None) => String::new(),
            _ => return Err("invalid_proof_request"),
        };
        UnparsedPublicKey::new(&ED25519, &pubkey)
            .verify(
                &proof_message(
                    request.operation,
                    &request.public_key,
                    &request.nonce,
                    &digest,
                ),
                &signature,
            )
            .map_err(|_| "invalid_device_proof")?;
        let tx = sql(self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate))?;
        check_clock(&tx, at)?;
        if sql(tx.execute("DELETE FROM challenges WHERE nonce=?1 AND public_key=?2 AND operation=?3 AND expires_at>?4",params![request.nonce,request.public_key,request.operation.label(),at]))?!=1{
            return Err("invalid_or_replayed_challenge");
        }
        // A consumed challenge must not be reusable after a legitimate
        // registration rejection. Expected rejections occur before any registration write.
        let result = match request.operation {
            Operation::Renew => find_device(&tx, &request.public_key)?.ok_or("unregistered_device"),
            Operation::Register => register(&tx, &digest, &request.public_key, at),
        };
        let (device, customer, active) = match result {
            Ok(v) => v,
            Err(e)
                if matches!(
                    e,
                    "unregistered_device"
                        | "invalid_registration_key"
                        | "registration_key_used"
                        | "device_already_registered"
                        | "pc_limit"
                        | "customer_inactive"
                        | "base_inactive"
                ) =>
            {
                sql(tx.commit())?;
                return Err(e);
            }
            Err(e) => return Err(e),
        };
        let grant = build_grant(
            &tx,
            &self.key,
            &customer,
            &device,
            active,
            &pubkey,
            &request.nonce,
            at,
        )?;
        let signed = sign_grant(&self.key, &grant)?;
        sql(tx.execute(
            "INSERT INTO events(at,customer,device,action) VALUES(?1,?2,?3,?4)",
            params![
                at,
                customer,
                device,
                if grant.denial.is_some() {
                    "deny"
                } else {
                    request.operation.label()
                }
            ],
        ))?;
        sql(tx.commit())?;
        Ok(signed)
    }
}
fn check_clock(tx: &Transaction<'_>, at: i64) -> Result<()> {
    if at <= 0 {
        return Err("invalid_clock");
    }
    let last: i64 = sql(tx.query_row("SELECT last_time FROM meta WHERE id=1", [], |r| r.get(0)))?;
    if at < last {
        return Err("server_clock_rollback");
    }
    sql(tx.execute("UPDATE meta SET last_time=?1 WHERE id=1", [at]))?;
    Ok(())
}
type Device = (String, String, bool);
fn find_device(tx: &Transaction<'_>, public_key: &str) -> Result<Option<Device>> {
    sql(tx
        .query_row(
            "SELECT id,customer,active FROM devices WHERE public_key=?1",
            [public_key],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional())
}
fn enabled_base(tx: &Transaction<'_>, customer: &str, at: i64) -> Result<Option<i64>> {
    sql(tx.query_row("SELECT max(valid_until) FROM entitlements WHERE customer=?1 AND module='base' AND active=1 AND valid_until>?2",params![customer,at],|r|r.get(0)))
}
fn register(tx: &Transaction<'_>, digest: &str, public_key: &str, at: i64) -> Result<Device> {
    let (customer, expiry, used): (String, i64, Option<String>) = sql(tx
        .query_row(
            "SELECT customer,expires_at,consumed_device FROM registration_keys WHERE digest=?1",
            [digest],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional())?
    .ok_or("invalid_registration_key")?;
    if expiry <= at {
        return Err("invalid_registration_key");
    }
    let existing = find_device(tx, public_key)?;
    if let Some(used) = used {
        return match existing {
            Some(d) if d.0 == used && d.1 == customer => Ok(d),
            _ => Err("registration_key_used"),
        };
    }
    if existing.is_some() {
        return Err("device_already_registered");
    }
    let (active, limit): (bool, u32) = sql(tx.query_row(
        "SELECT active,pc_limit FROM customers WHERE id=?1",
        [&customer],
        |r| Ok((r.get(0)?, r.get(1)?)),
    ))?;
    if !active {
        return Err("customer_inactive");
    }
    if enabled_base(tx, &customer, at)?.is_none() {
        return Err("base_inactive");
    }
    let slots: u32 = sql(tx.query_row(
        "SELECT count(*) FROM devices WHERE customer=?1 AND active=1",
        [&customer],
        |r| r.get(0),
    ))?;
    if slots >= limit {
        return Err("pc_limit");
    }
    let device = random_token()?;
    sql(tx.execute(
        "INSERT INTO devices VALUES(?1,?2,?3,1,?4)",
        params![device, customer, public_key, at],
    ))?;
    if sql(tx.execute("UPDATE registration_keys SET consumed_device=?2 WHERE digest=?1 AND consumed_device IS NULL",params![digest,device]))?!=1{return Err("database_error");}
    Ok((device, customer, true))
}
fn build_grant(
    tx: &Transaction<'_>,
    key: &Ed25519KeyPair,
    customer: &str,
    device: &str,
    device_active: bool,
    pubkey: &[u8],
    nonce: &str,
    at: i64,
) -> Result<Grant> {
    let active: bool = sql(tx.query_row(
        "SELECT active FROM customers WHERE id=?1",
        [customer],
        |r| r.get(0),
    ))?;
    let base = enabled_base(tx, customer, at)?;
    let denial = if !device_active {
        Some("device_revoked")
    } else if !active {
        Some("customer_inactive")
    } else if base.is_none() {
        Some("base_inactive")
    } else {
        None
    };
    let expiry = if denial.is_some() {
        at
    } else {
        base.unwrap()
            .min(at.checked_add(GRACE_SECONDS).ok_or("invalid_clock")?)
    };
    let mut entitlements = Vec::new();
    if denial.is_none() {
        let mut stmt=sql(tx.prepare("SELECT module,max(valid_until) FROM entitlements WHERE customer=?1 AND active=1 AND valid_until>?2 GROUP BY module ORDER BY module"))?;
        let rows = sql(stmt.query_map(params![customer, at], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
        }))?;
        for row in rows {
            let (module, until) = sql(row)?;
            entitlements.push(Entitlement {
                module,
                valid_until: until.min(expiry),
            });
        }
    }
    Ok(Grant {
        version: VERSION,
        key_id: key_id(key),
        request_nonce: nonce.to_owned(),
        customer_id: customer.to_owned(),
        device_id: device.to_owned(),
        device_key_digest: hash(pubkey),
        issued_at: at,
        valid_until: expiry,
        entitlements,
        denial: denial.map(str::to_owned),
    })
}
